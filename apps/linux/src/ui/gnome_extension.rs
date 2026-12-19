//! pytty's GNOME Shell extension "PyTTY Terminal Extensions"
//! (`apps/linux/gnome-shell-extension/`, docs/linux.md "GNOME Shell extension"). GNOME
//! places every new window itself; the extension runs in GNOME Shell, puts the hotkey window
//! where `[hotkey]` says and each terminal window at the place that pytty gives it.
//!
//! This module serves the D-Bus object that the extension reads, knows when the extension
//! is active, and installs, updates, turns on and removes it, each only after a click in
//! Preferences > Appearance. All of it happens only where
//! [`Desktop::uses_extension`](super::quick::Desktop::uses_extension) says so: on any
//! other desktop there is no object, no host command, no row and no log line.

use std::cell::{Cell, RefCell};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::Mutex;

use adw::prelude::*;
use gtk::{gio, glib};
use pytty_core::KeyChord;
use pytty_core::WindowId;
use pytty_core::config::{HotkeyConfig, VisorConfig};
use pytty_core::hotkey_frame::Length;
use pytty_core::window_placement::{PlaceReport, WindowScreen, WindowTarget};
use pytty_core::workspace::{WindowFrame, WindowState};

use super::app::{PyTTYApplication, with_ws};
use super::gnome_keys;
use super::quick::{self, Desktop, Lengths};
use super::window::{PyTTYWindow, state_name};

mod gate;
use gate::{Confirmation, Effect, Gate, Key};
pub use gate::{Target, target_of};

pub const UUID: &str = "pytty@perkelelabs.com";
/// The object of contract 3 (issue #35, ADR 0022): the hotkey window and the terminal
/// windows.
const OBJECT_PATH: &str = "/com/perkelelabs/PyTTY/ShellExtension";
const INTERFACE: &str = "com.perkelelabs.PyTTY.ShellExtension";
/// The `Version` property: the D-Bus contract (`CONTRACT` in extension.js). pytty ignores
/// a `Hello` without this `contract`.
const CONTRACT: u32 = 3;
/// The version of the bundled extension (`VERSION` in extension.js). 3: contract 3 and the
/// terminal windows. 4: it undoes a maximize of the hotkey window. 6: Quake visor.
const VERSION: u32 = 6;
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
    (
        "windows.js",
        include_str!("../../gnome-shell-extension/windows.js"),
    ),
];

const INTROSPECTION: &str = r#"<node>
  <interface name="com.perkelelabs.PyTTY.ShellExtension">
    <property name="Version" type="u" access="read"/>
    <method name="Hello"><arg name="extension" type="a{sv}" direction="in"/></method>
    <method name="Goodbye"/>
    <method name="Screens"><arg name="screens" type="aa{sv}" direction="in"/></method>
    <method name="GetHotkey"><arg name="hotkey" type="a{sv}" direction="out"/></method>
    <signal name="HotkeyChanged"><arg name="hotkey" type="a{sv}"/></signal>
    <method name="GetWindows">
      <arg name="serial" type="u" direction="out"/>
      <arg name="windows" type="aa{sv}" direction="out"/>
    </method>
    <signal name="WindowsChanged"><arg name="serial" type="u"/></signal>
    <signal name="Restarting"/>
    <method name="Applied"><arg name="serial" type="u" direction="in"/></method>
    <method name="WindowFrame"><arg name="frame" type="a{sv}" direction="in"/></method>
  </interface>
</node>"#;
/// The checks of `Screens`: at most this many screens, this many bytes in each text.
const MAX_SCREENS: usize = 16;
const MAX_TEXT: usize = 128;
/// The range of each number of the frame in `WindowFrame`, in logical pixels.
const MAX_LENGTH: f64 = 32767.0;

/// The extension between its `Hello` and its `Goodbye` (or until it leaves the bus).
struct Peer {
    name: String,
    version: u32,
    /// Ends the watch of its bus name (gio does not export the type of the watch id).
    unwatch: Box<dyn FnOnce()>,
}

struct Service {
    connection: gio::DBusConnection,
    /// The object, the extension and the last valid `Screens` of that extension.
    object: gio::RegistrationId,
    peer: Option<Peer>,
    screens: Vec<WindowScreen>,
    /// The last placement sent, so that a change goes out once.
    sent: Option<glib::Variant>,
    /// Called when the extension comes or goes.
    listeners: Vec<Box<dyn Fn()>>,
}

impl Service {
    fn new(connection: gio::DBusConnection, object: gio::RegistrationId) -> Self {
        Self {
            connection,
            object,
            peer: None,
            screens: Vec::new(),
            sent: None,
            listeners: Vec::new(),
        }
    }
}

thread_local! {
    static SERVICE: RefCell<Option<Service>> = const { RefCell::new(None) };
    /// When the terminal windows show (`gate.rs`); used only where the desktop uses the
    /// extension.
    static GATE: RefCell<Gate> = RefCell::new(Gate::new(false, None));
    /// Keeps the app while the first windows wait: GApplication ends an app with no window.
    static WAIT_HOLD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
}

/// The state file (in `Config::state_dir()`) with the contract of the extension that greeted
/// the last time: at a start, pytty waits for the extension when it has 3.
const STATE_FILE: &str = "gnome-extension";

/// The time of the gate: ms of the monotonic clock.
fn now() -> u64 {
    u64::try_from(glib::monotonic_time() / 1000).unwrap_or_default()
}

/// Gives the gate `event`, then runs its effects (after the borrow: they open windows).
fn gate(event: impl FnOnce(&mut Gate) -> Vec<Effect>) {
    let effects = GATE.with_borrow_mut(event);
    run_effects(effects);
}

fn run_effects(effects: Vec<Effect>) {
    let Some(app) = PyTTYApplication::get() else {
        return;
    };
    for effect in effects {
        match effect {
            Effect::FirstWindows {
                from_extension,
                forget,
            } => {
                app.first_windows(from_extension, forget);
                WAIT_HOLD.take();
                gate(Gate::first_windows_done);
            }
            Effect::OpenWindow => app.open_window(),
            Effect::Show(key) => {
                if let Some(win) = app.window_by_id(key) {
                    win.present();
                }
            }
            Effect::Map(key) => {
                if let Some(win) = app.window_by_id(key) {
                    win.set_visible(true);
                }
            }
            Effect::Cancelled(key) => {
                let window = app.window_by_id(key).and_downcast::<PyTTYWindow>();
                if let Some(id) = window.and_then(|win| win.id()) {
                    with_ws(|ws| ws.cancel_window_target(id));
                }
            }
            Effect::Emit(serial) => windows_changed(serial),
            Effect::Timer(at) => {
                let delay = std::time::Duration::from_millis(at.saturating_sub(now()));
                glib::timeout_add_local_once(delay, || {
                    gate(|gate| gate.tick(now()));
                    gate(Gate::flush);
                });
            }
            Effect::File(contract) => {
                let text = contract.map(|contract| format!("{contract}\n"));
                if let Err(err) = pytty_core::config::write_state(STATE_FILE, text.as_deref()) {
                    log::warn!("extension: the state file: {err}");
                }
            }
            Effect::Log(level, line) => log::log!(level, "{line}"),
        }
    }
}

/// An activation that is not the start of the hotkey window: the first one opens the first
/// windows, when the extension has sent its screens or cannot come any more; each later one
/// opens a window.
pub fn activate() {
    gate(|gate| gate.activate(now()));
    if waiting() {
        WAIT_HOLD.set(PyTTYApplication::get().map(|app| app.hold()));
    }
}

/// Whether the first windows wait for the extension: the session is not restored yet, so
/// a quit then must not save it.
pub fn waiting() -> bool {
    GATE.with_borrow(Gate::waiting)
}

/// A terminal window opens with `target`: whether pytty holds it until the extension has
/// the target (`Applied`), at most until its limit. Else the caller shows it now.
pub fn hold(win: &PyTTYWindow, target: Target) -> bool {
    let (held, effects) = GATE.with_borrow_mut(|gate| gate.open(key(win), target, now()));
    run_effects(effects);
    held
}

/// Whether pytty holds `win`: nothing else shows it then.
pub fn is_held(win: &PyTTYWindow) -> bool {
    GATE.with_borrow(|gate| gate.is_held(key(win)))
}

/// The window with the GTK id `key` closed (also at the end of the process).
pub fn closed(key: Key) {
    let _ = GATE.try_with(|gate| gate.borrow_mut().closed(key));
}

/// The end of a turn that can open windows or change targets: one `WindowsChanged` for all
/// of it.
pub fn flush() {
    gate(Gate::flush);
}

/// The GTK id of `win`, the last part of its object path.
fn key(win: &PyTTYWindow) -> Key {
    gtk::prelude::ApplicationWindowExt::id(win)
}

/// Each open terminal window: not the hotkey window, also a window from a tab that the core
/// does not know yet.
fn terminal_windows(app: &PyTTYApplication) -> Vec<PyTTYWindow> {
    let hotkey = app.quick_window();
    app.windows()
        .into_iter()
        .filter_map(|win| win.downcast::<PyTTYWindow>().ok())
        .filter(|win| Some(win) != hotkey.as_ref())
        .collect()
}

fn windows_changed(serial: u32) {
    emit("WindowsChanged", Some(&(serial,).to_variant()));
}

/// pytty restarts: its windows close and the new pytty opens them again. The extension
/// keeps each workspace with a terminal window for some seconds, so that GNOME does not
/// remove a workspace that is empty for a moment and the saved numbers stay right.
pub fn restarting() {
    emit("Restarting", None);
    // The signal leaves before the windows close.
    SERVICE.with_borrow(|service| {
        if let Some(service) = service
            && let Err(err) = service.connection.flush_sync(gio::Cancellable::NONE)
        {
            glib::g_warning!("pytty", "GNOME Shell extension signal: {err}");
        }
    });
}

fn emit(signal: &str, args: Option<&glib::Variant>) {
    SERVICE.with_borrow(|service| {
        let Some(service) = service.as_ref() else {
            return;
        };
        if let Err(err) = service
            .connection
            .emit_signal(None, OBJECT_PATH, INTERFACE, signal, args)
        {
            glib::g_warning!("pytty", "GNOME Shell extension signal: {err}");
        }
    });
}

/// Serves the object, from `dbus_register`: before pytty asks for its bus name, so an
/// extension that sees the name finds the object. GTK does not run yet, so only the
/// environment says GNOME here; [`start`] removes the object on GNOME on X11.
pub fn register(connection: &gio::DBusConnection) {
    if !gnome_keys::is_gnome(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref()) {
        return;
    }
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
        Ok(id) => SERVICE.set(Some(Service::new(connection.clone(), id))),
        Err(err) => glib::g_warning!("pytty", "GNOME Shell extension object: {err}"),
    }
}

/// Removes the object and forgets the extension: from `dbus_unregister` (a second
/// instance, or the end), and where the desktop does not use the extension.
pub fn unregister() {
    let Some(service) = SERVICE.take() else {
        return;
    };
    let _ = service.connection.unregister_object(service.object);
    if let Some(peer) = service.peer {
        (peer.unwatch)();
    }
}

/// On the desktop that uses the extension: the gate reads the state file (the contract of
/// the extension of the run before), and `HotkeyChanged` goes out once. Elsewhere the
/// object goes.
pub fn start() {
    if !Desktop::current().uses_extension() {
        unregister();
        return;
    }
    let file = pytty_core::config::read_state(STATE_FILE).map(|text| text.parse().unwrap_or(0));
    GATE.set(Gate::new(true, file));
    // An extension that asked before pytty had its workspace greets at this signal.
    placement_changed();
}

/// `sender` is the extension now: it replaces the one before it.
fn hello(sender: &str, version: u32) {
    let name = sender.to_owned();
    SERVICE.with_borrow_mut(|service| {
        let Some(service) = service else { return };
        service.screens.clear();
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
            unwatch: Box::new(move || gio::bus_unwatch_name(watch)),
        });
    });
    changed();
    check_reminder();
}

fn goodbye(sender: &str) {
    let left = SERVICE.with_borrow_mut(|service| {
        let service = service.as_mut()?;
        if service.peer.as_ref()?.name != sender {
            return None;
        }
        service.screens.clear();
        service.peer.take()
    });
    let Some(peer) = left else {
        return;
    };
    (peer.unwatch)();
    gate(|gate| gate.gone(now()));
    flush();
    changed();
    // The reminder stays: GNOME turns the extension off at each screen lock, and the row
    // must not come and go. A `Hello` of the new version hides it.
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

/// The version of the active extension (one that said `Hello` with contract 3); `None`
/// when no extension is active.
pub fn active() -> Option<u32> {
    SERVICE.with_borrow(|service| Some(service.as_ref()?.peer.as_ref()?.version))
}

/// Sends `HotkeyChanged` when the placement differs from the last one sent.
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
        let args = glib::Variant::tuple_from_iter([placement.clone()]);
        if let Err(err) = service.connection.emit_signal(
            None,
            OBJECT_PATH,
            INTERFACE,
            "HotkeyChanged",
            Some(&args),
        ) {
            glib::g_warning!("pytty", "GNOME Shell extension signal: {err}");
        }
        service.sent = Some(placement);
    });
}

/// The placement of the hotkey window and visor settings now.
fn placement() -> glib::Variant {
    let (config, visor) = with_ws(|ws| (ws.config().hotkey.clone(), ws.config().visor.clone()));
    let window = PyTTYApplication::get()
        .and_then(|app| {
            let path = app.dbus_object_path()?;
            let id = gtk::prelude::ApplicationWindowExt::id(&app.quick_window()?);
            Some(window_path(&path, id))
        })
        .unwrap_or_default();
    placement_variant(&config, &visor, &window, quick::lengths_now())
}

/// The `a{sv}` of `GetHotkey` and `HotkeyChanged`: `window` is the GTK object path of
/// the hotkey window (empty when there is none); `height` and `width` are `a{sv}` with
/// `share` (`d`, of the work area) or `pixels` (`d`, logical pixels of the rows or columns);
/// `visor_*` configure the slide-down Quake visor on the main PyTTY window.
fn placement_variant(
    config: &HotkeyConfig,
    visor: &VisorConfig,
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
    let visor_shortcut = if visor.enabled && !visor.shortcut.trim().is_empty() {
        visor
            .shortcut
            .parse::<KeyChord>()
            .ok()
            .and_then(|c| super::keys::accel(&c))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let dict = glib::VariantDict::new(None);
    dict.insert("window", window);
    dict.insert("position", config.position.as_str());
    dict.insert("screen", config.screen.as_str());
    dict.insert_value("height", &length(height));
    dict.insert_value("width", &length(width));
    dict.insert("animation_ms", config.animation_ms);
    dict.insert("all_workspaces", config.all_workspaces);
    dict.insert("visor_enabled", visor.enabled);
    dict.insert("visor_shortcut", visor_shortcut.as_str());
    dict.insert("visor_show_ms", visor.show_ms);
    dict.insert("visor_hide_ms", visor.hide_ms);
    dict.end()
}

// ---- Contract 3 -------------------------------------------------------------------------

/// A call on the object. Each call succeeds, also one that pytty ignores: an
/// error would write a line in the log of GNOME Shell. The reason goes to the debug log.
fn method_call(
    sender: Option<&str>,
    method: &str,
    parameters: &glib::Variant,
    invocation: gio::DBusMethodInvocation,
) {
    // No workspace: a second instance (its object goes before a call can come).
    let ready = PyTTYApplication::get().is_some_and(|app| app.has_workspace());
    let reply = match method {
        "GetHotkey" => Some(glib::Variant::tuple_from_iter([if ready {
            placement()
        } else {
            glib::VariantDict::new(None).end()
        }])),
        "GetWindows" => Some(windows_now()),
        _ => None,
    };
    invocation.return_value(reply.as_ref());
    let Some(sender) = sender.filter(|_| ready) else {
        return;
    };
    let peer = SERVICE.with_borrow(|service| Some(service.as_ref()?.peer.as_ref()?.name.clone()));
    let done = match method {
        "Hello" => contract3_version(&parameters.child_value(0)).map(|version| {
            log::debug!("extension: hello of contract 3 from {sender}, version {version}");
            hello(sender, version);
            let extension = glib::VariantDict::new(Some(&parameters.child_value(0)));
            let shell = text(&extension, "shell").unwrap_or_default();
            gate(|gate| gate.hello(now(), version, &shell));
        }),
        "Goodbye" => {
            goodbye(sender);
            Ok(())
        }
        "Screens" | "Applied" | "WindowFrame" if !accepts(peer.as_deref(), sender) => {
            Err("not the sender of the last Hello".to_owned())
        }
        "Screens" => parse_screens(&parameters.child_value(0)).map(|screens| {
            SERVICE.with_borrow_mut(|service| {
                if let Some(service) = service {
                    service.screens.clone_from(&screens);
                }
            });
            screens_changed(screens);
        }),
        "Applied" => {
            let serial = parameters.child_value(0).get::<u32>().unwrap_or_default();
            gate(|gate| gate.applied(serial, now()));
            Ok(())
        }
        "WindowFrame" => {
            let connectors: Vec<String> = SERVICE.with_borrow(|service| {
                service
                    .iter()
                    .flat_map(|service| service.screens.iter().map(|s| s.connector.clone()))
                    .collect()
            });
            parse_frame(&parameters.child_value(0), terminal_window, &connectors)
                .map(|((key, id), report)| frame_reported(key, id, report))
        }
        _ => Ok(()),
    };
    if let Err(reason) = done {
        log::debug!("extension: ignored {method} of {sender}: {reason}");
    }
}

/// The reply of `GetWindows` now: the serial of the gate, and each open terminal window
/// with its target.
fn windows_now() -> glib::Variant {
    let windows: Vec<(String, Option<Target>)> = PyTTYApplication::get()
        .and_then(|app| {
            let app_path = app.dbus_object_path()?;
            Some(GATE.with_borrow(|gate| {
                terminal_windows(&app)
                    .iter()
                    .map(|win| {
                        let key = key(win);
                        (window_path(&app_path, key), gate.target(key).cloned())
                    })
                    .collect()
            }))
        })
        .unwrap_or_default();
    windows_reply(GATE.with_borrow(Gate::serial), &windows)
}

/// A valid `Screens` (T1): the core gets the list, and each terminal window that is open
/// then gets the target of its home place or none. The first windows of a cold start that
/// waited for the extension open on the list.
fn screens_changed(screens: Vec<WindowScreen>) {
    let Some(app) = PyTTYApplication::get() else {
        return;
    };
    let connectors: Vec<String> = screens.iter().map(|s| s.connector.clone()).collect();
    let mut targets = with_ws(|ws| ws.set_screens(screens));
    let windows: Vec<(PyTTYWindow, Option<WindowTarget>)> = terminal_windows(&app)
        .into_iter()
        .map(|win| {
            let target = win
                .id()
                .and_then(|id| targets.iter().position(|(w, _)| *w == id))
                .map(|i| targets.swap_remove(i).1);
            (win, target)
        })
        .collect();
    gate(|gate| gate.screens(now(), &connectors));
    // A window that pytty holds still opens: GTK gets the size and the state of its new
    // target before the first buffer, and the extension gets only the state of a full screen.
    let list: Vec<(Key, Option<Target>)> = windows
        .iter()
        .map(|(win, target)| {
            let opening = is_held(win);
            if let Some(target) = target.as_ref().filter(|_| opening) {
                win.apply_opening(&target.place);
            }
            (key(win), target.as_ref().map(|t| target_of(t, opening)))
        })
        .collect();
    gate(|gate| gate.retarget(&list, now()));
    flush();
}

/// A valid `WindowFrame` of the window `key` (core id `id`). A confirmation (`placed`) that
/// the extension sent before it had the present target of the window is none (G2): the
/// core ignores it, as each other report while the window waits for a target (P1).
fn frame_reported(key: Key, id: WindowId, report: PlaceReport) {
    let placed = matches!(report, PlaceReport::Shell { placed: true, .. });
    if placed && GATE.with_borrow_mut(|gate| gate.confirmed(key)) == Confirmation::Stale {
        log::debug!("extension: window {key}: a confirmation of an earlier target");
        return;
    }
    log::debug!("extension: window {key} frame {report:?}");
    with_ws(|ws| ws.report_window_place(id, report));
}

/// The version of the extension when its `Hello` is for contract 3; else why pytty ignores
/// the `Hello`.
fn contract3_version(extension: &glib::Variant) -> Result<u32, String> {
    let dict = glib::VariantDict::new(Some(extension));
    match value::<u32>(&dict, "contract")? {
        Some(CONTRACT) => Ok(value(&dict, "version")?.unwrap_or(0)),
        Some(contract) => Err(format!("contract {contract}")),
        None => Err("no contract".to_owned()),
    }
}

/// Whether a `Screens`, `Applied` or `WindowFrame` of `sender` counts: only the sender of
/// the last valid `Hello` (`peer`) sends them.
fn accepts(peer: Option<&str>, sender: &str) -> bool {
    peer == Some(sender)
}

/// The value of `key`: none when it is absent, an error when it has another type.
fn value<T: glib::prelude::FromVariant>(
    dict: &glib::VariantDict,
    key: &str,
) -> Result<Option<T>, String> {
    dict.lookup(key)
        .map_err(|_| format!("{key} is not {}", T::static_variant_type().as_str()))
}

fn required<T: glib::prelude::FromVariant>(
    dict: &glib::VariantDict,
    key: &str,
) -> Result<T, String> {
    value(dict, key)?.ok_or_else(|| format!("no {key}"))
}

/// The list of `Screens` (`aa{sv}`), when each check passes: at most 16 screens; each
/// `connector` there, not empty and unique; each text at most 128 bytes (an absent one is
/// empty); each number there and finite; the width, the height and the scale above 0.
fn parse_screens(screens: &glib::Variant) -> Result<Vec<WindowScreen>, String> {
    if screens.n_children() > MAX_SCREENS {
        return Err(format!("{} screens", screens.n_children()));
    }
    let mut list: Vec<WindowScreen> = Vec::new();
    for screen in screens.iter() {
        let dict = glib::VariantDict::new(Some(&screen));
        let connector = text(&dict, "connector")?;
        if connector.is_empty() {
            return Err("a screen with no connector".to_owned());
        }
        if list.iter().any(|s| s.connector == connector) {
            return Err(format!("the connector {connector} two times"));
        }
        let number = |key: &str, min: f64| -> Result<f64, String> {
            let number: f64 = required(&dict, key)?;
            if number.is_finite() && number > min {
                Ok(number)
            } else {
                Err(format!("{key} is {number}"))
            }
        };
        // Only its type counts: the placement does not keep it.
        value::<bool>(&dict, "primary")?;
        list.push(WindowScreen {
            vendor: text(&dict, "vendor")?,
            product: text(&dict, "product")?,
            serial: text(&dict, "serial")?,
            x: number("x", f64::NEG_INFINITY)?,
            y: number("y", f64::NEG_INFINITY)?,
            width: number("width", 0.0)?,
            height: number("height", 0.0)?,
            scale: number("scale", 0.0)?,
            connector,
        });
    }
    Ok(list)
}

/// A text of `Screens`: at most 128 bytes, empty when absent.
fn text(dict: &glib::VariantDict, key: &str) -> Result<String, String> {
    let text: String = value(dict, key)?.unwrap_or_default();
    if text.len() > MAX_TEXT {
        return Err(format!("{key} has {} bytes", text.len()));
    }
    Ok(text)
}

/// The report of `WindowFrame` (`a{sv}`) and its window (the GTK id and the core id), when
/// each check passes: `window` gives a terminal window by `window_of`; `screen` is one of
/// `connectors` (of the last valid `Screens`); `state` is known; with `normal` the frame is
/// there, `width` and `height` from 1 to 32767, `x` and `y` from -32767 to 32767. The state
/// `other` (GNOME tiled the window or maximized it in one direction) is `Normal` with no
/// frame. `placed`: the report confirms the target of the window.
fn parse_frame(
    frame: &glib::Variant,
    window_of: impl Fn(&str) -> Option<(Key, WindowId)>,
    connectors: &[String],
) -> Result<((Key, WindowId), PlaceReport), String> {
    let dict = glib::VariantDict::new(Some(frame));
    let path: String = required(&dict, "window")?;
    let id = window_of(&path).ok_or_else(|| format!("{path} is not a terminal window"))?;
    let connector: String = required(&dict, "screen")?;
    if !connectors.contains(&connector) {
        return Err(format!("the screen {connector} is not in the last Screens"));
    }
    let state: String = required(&dict, "state")?;
    let (state, frame) = match state.as_str() {
        "normal" => {
            let number = |key: &str, min: f64| -> Result<f64, String> {
                let number: f64 = required(&dict, key)?;
                if (min..=MAX_LENGTH).contains(&number) {
                    Ok(number)
                } else {
                    Err(format!("{key} is {number}"))
                }
            };
            let frame = WindowFrame {
                x: number("x", -MAX_LENGTH)?,
                y: number("y", -MAX_LENGTH)?,
                width: number("width", 1.0)?,
                height: number("height", 1.0)?,
            };
            (WindowState::Normal, Some(frame))
        }
        "maximized" => (WindowState::Maximized, None),
        "fullscreen" => (WindowState::Fullscreen, None),
        "other" => (WindowState::Normal, None),
        _ => return Err(format!("the state {state}")),
    };
    let placed = value(&dict, "placed")?.unwrap_or(false);
    Ok((
        id,
        PlaceReport::Shell {
            connector,
            state,
            frame,
            placed,
            workspace: value(&dict, "workspace")?,
            all_workspaces: value(&dict, "all_workspaces")?.unwrap_or(false),
            minimized: value(&dict, "minimized")?.unwrap_or(false),
        },
    ))
}

/// The GTK object path of the window with the GTK id `id`, of the application at
/// `app_path`.
fn window_path(app_path: &str, id: u32) -> String {
    format!("{app_path}/window/{id}")
}

/// The GTK id of the window at `path`, when it is a window of the application at
/// `app_path` ([`window_path`] backwards).
fn gtk_id_of(app_path: &str, path: &str) -> Option<u32> {
    let id = path
        .strip_prefix(app_path)?
        .strip_prefix("/window/")?
        .parse()
        .ok()?;
    (window_path(app_path, id) == path).then_some(id)
}

/// The terminal window at `path`: one of `windows` (the GTK id and the core id of each
/// open window), not the hotkey window (`hotkey`, its GTK id).
fn window_at(
    app_path: &str,
    path: &str,
    windows: &[(Key, WindowId)],
    hotkey: Option<Key>,
) -> Option<(Key, WindowId)> {
    let gtk_id = gtk_id_of(app_path, path).filter(|&id| Some(id) != hotkey)?;
    windows.iter().find(|(id, _)| *id == gtk_id).copied()
}

/// The terminal window of this pytty at the object path `path`.
fn terminal_window(path: &str) -> Option<(Key, WindowId)> {
    let app = PyTTYApplication::get()?;
    let windows: Vec<(Key, WindowId)> = app
        .pytty_windows()
        .iter()
        .filter_map(|win| Some((key(win), win.id()?)))
        .collect();
    let hotkey = app.quick_window().map(|win| key(&win));
    window_at(&app.dbus_object_path()?, path, &windows, hotkey)
}

/// The `target` of a window in `GetWindows`: `state` (`s`) always, `screen` (`s`), `x`
/// and `y`, `width` and `height` (`d`), `workspace` and `order` (`u`) when the target has
/// them, and `all_workspaces`, `minimized` and `focus` (`b`) when they are true.
fn target_variant(target: &Target) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    dict.insert("state", state_name(target.state));
    if let Some(screen) = &target.screen {
        dict.insert("screen", screen.as_str());
    }
    if let Some((x, y)) = target.position {
        dict.insert("x", x);
        dict.insert("y", y);
    }
    if let Some((width, height)) = target.size {
        dict.insert("width", width);
        dict.insert("height", height);
    }
    if let Some(workspace) = target.workspace {
        dict.insert("workspace", workspace);
    }
    for (key, on) in [
        ("all_workspaces", target.all_workspaces),
        ("minimized", target.minimized),
        ("focus", target.stack.is_some_and(|s| s.focus)),
    ] {
        if on {
            dict.insert(key, true);
        }
    }
    if let Some(stack) = target.stack {
        dict.insert("order", stack.order);
    }
    dict.end()
}

/// The reply of `GetWindows`, `(uaa{sv})`: the serial of the list, and for each open
/// terminal window its object path (`window`) and, while it waits for one, its `target`.
fn windows_reply(serial: u32, windows: &[(String, Option<Target>)]) -> glib::Variant {
    let list = windows.iter().map(|(path, target)| {
        let dict = glib::VariantDict::new(None);
        dict.insert("window", path.as_str());
        if let Some(target) = target {
            dict.insert_value("target", &target_variant(target));
        }
        dict.end()
    });
    glib::Variant::tuple_from_iter([
        serial.to_variant(),
        glib::Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, list),
    ])
}

// ---- The extension on the host -------------------------------------------------------

/// Whether the installed files are the ones of this pytty.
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
        return if report.files == Files::Different {
            state(
                "An update of the extension is available.",
                Some(Action::Update),
            )
        } else if version < VERSION {
            // The files of this pytty are on disk: GNOME Shell loads them at its start.
            state(
                "The new version of the extension starts at the next login. Log out and log in again.",
                Some(Action::Remove),
            )
        } else {
            state(
                "The extension places the windows of pytty.",
                Some(Action::Remove),
            )
        };
    }
    let supported = report.shell.is_some_and(|v| SHELL_VERSIONS.contains(&v));
    if !supported || report.loaded == Loaded::OutOfDate {
        return state("This GNOME version cannot use the extension.", None);
    }
    match (report.files, report.loaded) {
        (Files::Missing, _) => state(
            "GNOME chooses the screen and the place of each window. With the PyTTY extension for GNOME Shell, a window comes back where it was, and the hotkey window opens at the screen edge.",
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

/// The update notice gets its second line, which recommends the extension: where the row of
/// the preferences offers Install (a supported GNOME with extensions on, and no files).
pub fn recommends(report: &Report) -> bool {
    report.files == Files::Missing
        && report.shell.is_some_and(|v| SHELL_VERSIONS.contains(&v))
        && report.loaded != Loaded::OutOfDate
        && !report.all_off
}

/// After Relaunch to Update pytty writes its files over those of an installed extension
/// that differ (ADR 0027). It installs nothing.
pub fn writes_after_relaunch(files: Files) -> bool {
    files == Files::Different
}

/// The state file with the `VERSION` whose reminder the user dismissed.
const REMINDER_STATE: &str = "extension-reminder-declined";

/// The reminder to log out: the extension that runs (`active`) is older than the files of
/// this pytty, which are on disk, and the user did not dismiss the reminder of this
/// `VERSION`.
fn reminder_due(active: Option<u32>, files: Files, declined: Option<u32>) -> bool {
    active.is_some_and(|version| version < VERSION)
        && files == Files::Same
        && declined.is_none_or(|declined| declined < VERSION)
}

fn parse_declined(text: &str) -> Option<u32> {
    text.trim().parse().ok()
}

/// Gives `then` whether the update notice recommends the extension ([`recommends`]). It
/// checks the host on a worker thread. `false` on a desktop that does not use the
/// extension.
pub fn recommendation(then: impl FnOnce(bool) + 'static) {
    if SERVICE.with_borrow(Option::is_none) {
        then(false);
        return;
    }
    glib::spawn_future_local(async move {
        let report = gio::spawn_blocking(report)
            .await
            .unwrap_or_else(|_| Err("the worker thread failed".to_owned()));
        if let Err(err) = &report {
            log::warn!("GNOME Shell extension: {err}");
        }
        then(report.is_ok_and(|report| recommends(&report)));
    });
}

/// The launch after Relaunch to Update: write the files of this pytty over those of an
/// installed extension that differ, on a worker thread (ADR 0027). Then check the reminder.
pub fn update_after_relaunch() {
    if SERVICE.with_borrow(Option::is_none) {
        return;
    }
    glib::spawn_future_local(async move {
        let written = gio::spawn_blocking(|| {
            let _one = CHANGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let files = files_state(&host_files()?);
            if !writes_after_relaunch(files) {
                return Ok(false);
            }
            write_files().map(|()| true)
        })
        .await
        .unwrap_or_else(|_| Err("the worker thread failed".to_owned()));
        match written {
            Ok(true) => {
                log::info!("GNOME Shell extension: the files of this pytty are written");
                check_reminder();
            }
            Ok(false) => {}
            // The row of the preferences offers Update.
            Err(err) => log::warn!("GNOME Shell extension: cannot write the files: {err}"),
        }
    });
}

/// Shows or hides the reminder to log out in each window ([`reminder_due`]). It reads the
/// files on the host on a worker thread, only while an older extension runs.
fn check_reminder() {
    let active = active();
    if !active.is_some_and(|version| version < VERSION) {
        show_reminder(false);
        return;
    }
    glib::spawn_future_local(async move {
        let files = gio::spawn_blocking(|| host_files().map(|files| files_state(&files)))
            .await
            .unwrap_or_else(|_| Err("the worker thread failed".to_owned()));
        let declined = pytty_core::config::read_state(REMINDER_STATE)
            .as_deref()
            .and_then(parse_declined);
        let due = files.is_ok_and(|files| reminder_due(active, files, declined));
        show_reminder(due);
    });
}

fn show_reminder(shown: bool) {
    if let Some(app) = PyTTYApplication::get() {
        app.set_reminder(shown);
    }
}

/// "Dismiss" of the reminder: it goes, and it does not come again for this `VERSION`.
pub fn dismiss_reminder() {
    if let Err(err) = pytty_core::config::write_state(REMINDER_STATE, Some(&VERSION.to_string())) {
        log::warn!("{REMINDER_STATE}: {err}");
    }
    show_reminder(false);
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

/// The script of [`write_files`]: its arguments are pairs of a file name and its content.
/// It writes all files as `.new` files first and renames them only when all writes passed,
/// so a full disk does not leave old and new files together, which GNOME Shell would load
/// at the next login.
const WRITE: &str = r#"set -e
mkdir -p "$dir"
write() { while [ $# -ge 2 ]; do printf '%s' "$2" > "$dir/$1.new"; shift 2; done; }
rename() { while [ $# -ge 2 ]; do mv "$dir/$1.new" "$dir/$1"; shift 2; done; }
write "$@"
rename "$@""#;

/// Writes the files of this pytty on the host ([`WRITE`]). Blocks.
fn write_files() -> Result<(), String> {
    let mut args = Vec::new();
    for (name, content) in FILES {
        args.extend([*name, *content]);
    }
    host_script(WRITE, &args).map(drop)
}

/// Does `action` on the host. Blocks: call it through `gio::spawn_blocking`.
pub fn perform(action: Action) -> Result<(), String> {
    let _one = CHANGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    match action {
        Action::Install | Action::Update => {
            write_files()?;
            set_enabled(true)
        }
        Action::TurnOn => set_enabled(true),
        Action::Remove => {
            set_enabled(false)?;
            host_script(r#"rm -rf -- "$dir""#, &[]).map(drop)
        }
    }
}

// ---- The row of Preferences > Appearance -----------------------------------------------

/// The row of the extension and the action of its button.
struct ExtensionRow {
    row: adw::ActionRow,
    button: gtk::Button,
    action: Cell<Option<Action>>,
}

/// The group "GNOME Shell" with the row of the extension, on the desktop that uses it.
pub fn group() -> Option<adw::PreferencesGroup> {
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
    let group = adw::PreferencesGroup::builder()
        .title("GNOME Shell")
        .build();
    group.add(&shown.row);
    // The button keeps the row state; GTK drops the handler with the button.
    let state = shown.clone();
    shown.button.connect_clicked(move |_| run(&state));
    refresh(&shown);
    let weak = Rc::downgrade(&shown);
    connect_changed(move || {
        if let Some(shown) = weak.upgrade() {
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
    use pytty_core::window_placement::Stack;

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
        assert_eq!(
            not_installed,
            state(
                "GNOME chooses the screen and the place of each window. With the PyTTY extension for GNOME Shell, a window comes back where it was, and the hotkey window opens at the screen edge.",
                Some(Action::Install)
            )
        );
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
            state(
                "The extension places the windows of pytty.",
                Some(Action::Remove)
            )
        );
        // The new files are on disk, and the active extension is older: they start at the
        // next login, and Update would write the same files again.
        let old = row(
            &report(Files::Same, true, Loaded::Active),
            Some(VERSION - 1),
        );
        assert_eq!(
            old,
            state(
                "The new version of the extension starts at the next login. Log out and log in again.",
                Some(Action::Remove)
            )
        );
        let old_and_changed = row(
            &report(Files::Different, true, Loaded::Active),
            Some(VERSION - 1),
        );
        assert_eq!(old_and_changed.action, Some(Action::Update));
        let changed_while_active = row(
            &report(Files::Different, true, Loaded::Active),
            Some(VERSION),
        );
        assert_eq!(changed_while_active.action, Some(Action::Update));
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

    /// After Relaunch to Update the new pytty writes its files over an installed extension
    /// that has other files. (A launch that does not follow a relaunch does not call it: the
    /// first check of the preset restart-extension finds the old files after a launch. The
    /// write does not change the lists of GNOME, so a turned-off extension stays off: the
    /// preset restart-extension-off checks that.)
    #[test]
    fn a_relaunch_writes_the_files_of_an_installed_extension() {
        assert!(writes_after_relaunch(Files::Different));
        assert!(!writes_after_relaunch(Files::Same));
        assert!(!writes_after_relaunch(Files::Missing));
    }

    /// A write that fails in the middle renames no file: GNOME Shell never gets a mix of old
    /// and new files.
    #[test]
    fn a_failed_write_changes_no_file() {
        let data = std::env::temp_dir().join(format!("pytty-ext-write-{}", std::process::id()));
        let dir = data.join("gnome-shell/extensions").join(UUID);
        // The write of `b.new` fails: it is a directory.
        std::fs::create_dir_all(dir.join("b.new")).unwrap();
        std::fs::write(dir.join("a"), "old").unwrap();
        let script = format!("{DIRECTORY}\n{WRITE}");
        let status = std::process::Command::new("sh")
            .args(["-c", &script, "sh", UUID, "a", "new", "b", "new"])
            .env("XDG_DATA_HOME", &data)
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success());
        assert_eq!(std::fs::read_to_string(dir.join("a")).unwrap(), "old");
        std::fs::remove_dir_all(dir.join("b.new")).unwrap();
        let status = std::process::Command::new("sh")
            .args(["-c", &script, "sh", UUID, "a", "new", "b", "new"])
            .env("XDG_DATA_HOME", &data)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(dir.join("b")).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&data);
    }

    /// The second line of the notice recommends the extension where the preferences row
    /// offers Install: a supported GNOME, no files, and extensions on.
    #[test]
    fn the_notice_recommends_the_extension_where_it_can_be_installed() {
        let missing = report(Files::Missing, false, Loaded::No);
        assert!(recommends(&missing));
        assert!(!recommends(&report(Files::Same, true, Loaded::Active)));
        assert!(!recommends(&report(Files::Same, false, Loaded::Inactive)));
        assert!(!recommends(&report(Files::Different, true, Loaded::No)));
        let unsupported = Report {
            shell: Some(45),
            ..missing.clone()
        };
        assert!(!recommends(&unsupported));
        let unknown = Report {
            shell: None,
            ..missing.clone()
        };
        assert!(!recommends(&unknown));
        let all_off = Report {
            all_off: true,
            ..missing.clone()
        };
        assert!(!recommends(&all_off));
        let out_of_date = Report {
            loaded: Loaded::OutOfDate,
            ..missing
        };
        assert!(!recommends(&out_of_date));
    }

    /// The reminder to log out: an older extension runs, and the files of this pytty are on
    /// disk. Its "Dismiss" declines this `VERSION` only.
    #[test]
    fn the_reminder_comes_until_the_login_or_its_dismiss() {
        assert!(reminder_due(Some(VERSION - 1), Files::Same, None));
        assert!(!reminder_due(Some(VERSION), Files::Same, None));
        assert!(!reminder_due(None, Files::Same, None));
        // A failed write: the row offers Update, and no reminder comes.
        assert!(!reminder_due(Some(VERSION - 1), Files::Different, None));
        assert!(!reminder_due(Some(VERSION - 1), Files::Missing, None));
        assert!(!reminder_due(Some(VERSION - 1), Files::Same, Some(VERSION)));
        // A declined older version does not hide the reminder of this one.
        assert!(reminder_due(
            Some(VERSION - 1),
            Files::Same,
            Some(VERSION - 1)
        ));
        assert_eq!(parse_declined(&VERSION.to_string()), Some(VERSION));
        assert_eq!(parse_declined(" 7\n"), Some(7));
        assert_eq!(parse_declined("x"), None);
    }

    #[test]
    fn host_output() {
        assert_eq!(shell_major("GNOME Shell 46.0\n"), Some(46));
        assert_eq!(shell_major("GNOME Shell 50.6"), Some(50));
        assert_eq!(shell_major(""), None);
        assert_eq!(loaded_state(None), Loaded::No);
        let info = "pytty@perkelelabs.com\n  Name: PyTTY Terminal Extensions\n  State: ACTIVE\n";
        assert_eq!(loaded_state(Some(info)), Loaded::Active);
        assert_eq!(
            loaded_state(Some("  State: OUT OF DATE\n")),
            Loaded::OutOfDate
        );
        assert_eq!(files_state("absent\n"), Files::Missing);
        assert_eq!(files_state(&bundled_files()), Files::Same);
        assert_eq!(files_state("--- metadata.json\n{}"), Files::Different);
    }

    /// `just ext-install` writes the same files, so the row then shows them as the same.
    #[test]
    fn install_script_writes_the_bundled_files() {
        let script = include_str!("../../../../scripts/gnome-extension-install.sh");
        let names: Vec<&str> = FILES.iter().map(|(name, _)| *name).collect();
        assert!(script.contains(&format!("for file in {}; do", names.join(" "))));
        assert!(script.contains(&format!("uuid={UUID}\n")));
    }

    #[test]
    fn placement_content() {
        let config = HotkeyConfig::default();
        let visor = VisorConfig::default();
        let lengths = (Length::Share(0.4), Length::Pixels(1286.0));
        let placement =
            placement_variant(&config, &visor, "/com/perkelelabs/PyTTY/window/2", lengths);
        let dict = glib::VariantDict::new(Some(&placement));
        let get = |key: &str| dict.lookup_value(key, None).expect(key);
        assert_eq!(
            get("window").get::<String>().unwrap(),
            "/com/perkelelabs/PyTTY/window/2"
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
        assert!(get("visor_enabled").get::<bool>().unwrap());
        assert_eq!(get("visor_shortcut").get::<String>().unwrap(), "section");
        assert_eq!(get("visor_show_ms").get::<u32>().unwrap(), 150);
        assert_eq!(get("visor_hide_ms").get::<u32>().unwrap(), 100);
        assert_eq!(placement.type_().as_str(), "a{sv}");
    }

    /// An `a{sv}` with `entries`.
    fn dict(entries: &[(&str, glib::Variant)]) -> glib::Variant {
        let dict = glib::VariantDict::new(None);
        for (key, value) in entries {
            dict.insert_value(key, value);
        }
        dict.end()
    }

    fn vardicts(entries: impl IntoIterator<Item = glib::Variant>) -> glib::Variant {
        glib::Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, entries)
    }

    /// A valid screen of `Screens` with `changes` over its keys (`None` removes the key).
    fn screen(connector: &str, changes: &[(&str, Option<glib::Variant>)]) -> glib::Variant {
        let dict = glib::VariantDict::new(None);
        dict.insert("connector", connector);
        dict.insert("vendor", "MetaVendor");
        dict.insert("product", "MetaVirtualMonitor");
        dict.insert("serial", "0x00");
        for (key, value) in [
            ("x", 1000.0),
            ("y", 0.0),
            ("width", 1600.0),
            ("height", 1000.0),
            ("scale", 2.0),
        ] {
            dict.insert(key, value);
        }
        dict.insert("primary", true);
        for (key, value) in changes {
            match value {
                Some(value) => dict.insert_value(key, value),
                None => {
                    dict.remove(key);
                }
            }
        }
        dict.end()
    }

    fn screens(list: impl IntoIterator<Item = glib::Variant>) -> Result<Vec<WindowScreen>, String> {
        parse_screens(&vardicts(list))
    }

    /// The interface of contract 3 has each member of the plan (issue #35, 5.2).
    #[test]
    fn contract_3_interface() {
        let node = gio::DBusNodeInfo::for_xml(INTROSPECTION).expect("valid XML");
        let interface = node.lookup_interface(INTERFACE).expect(INTERFACE);
        assert!(interface.lookup_property("Version").is_some());
        for method in [
            "Hello",
            "Goodbye",
            "Screens",
            "GetHotkey",
            "GetWindows",
            "Applied",
            "WindowFrame",
        ] {
            assert!(interface.lookup_method(method).is_some(), "{method}");
        }
        for signal in ["HotkeyChanged", "WindowsChanged", "Restarting"] {
            assert!(interface.lookup_signal(signal).is_some(), "{signal}");
        }
    }

    #[test]
    fn hello_of_contract_3_only() {
        let hello = |contract: Option<glib::Variant>| {
            let mut entries = vec![("version", 3u32.to_variant())];
            entries.extend(contract.map(|c| ("contract", c)));
            contract3_version(&dict(&entries))
        };
        assert!(hello(None).is_err());
        assert!(hello(Some(2u32.to_variant())).is_err());
        assert!(hello(Some(4u32.to_variant())).is_err());
        assert!(hello(Some("3".to_variant())).is_err());
        assert_eq!(hello(Some(3u32.to_variant())), Ok(3));
        assert_eq!(
            contract3_version(&dict(&[("contract", 3u32.to_variant())])),
            Ok(0)
        );
    }

    #[test]
    fn only_the_peer_sends() {
        assert!(accepts(Some(":1.5"), ":1.5"));
        assert!(!accepts(Some(":1.5"), ":1.6"));
        assert!(!accepts(None, ":1.5"));
    }

    #[test]
    fn valid_screens() {
        let list = screens([
            screen("Meta-0", &[]),
            screen("Meta-1", &[("x", Some(0.0.to_variant())), ("vendor", None)]),
            screen("Meta-2", &[("primary", None), ("serial", None)]),
        ])
        .unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            WindowScreen {
                connector: "Meta-0".into(),
                vendor: "MetaVendor".into(),
                product: "MetaVirtualMonitor".into(),
                serial: "0x00".into(),
                x: 1000.0,
                y: 0.0,
                width: 1600.0,
                height: 1000.0,
                scale: 2.0,
            }
        );
        assert_eq!(list[1].vendor, "");
        assert_eq!(list[2].serial, "");
        assert_eq!(screens([]), Ok(Vec::new()));
        let longest = "v".repeat(128);
        assert!(screens([screen("Meta-0", &[("vendor", Some(longest.to_variant()))])]).is_ok());
        let many = (0..16).map(|i| screen(&format!("Meta-{i}"), &[]));
        assert_eq!(screens(many).unwrap().len(), 16);
    }

    #[test]
    fn invalid_screens() {
        let one = |changes: &[(&str, Option<glib::Variant>)]| screens([screen("Meta-0", changes)]);
        let too_many = (0..17).map(|i| screen(&format!("Meta-{i}"), &[]));
        assert!(screens(too_many).is_err());
        let long = Some("v".repeat(129).to_variant());
        for key in ["connector", "vendor", "product", "serial"] {
            assert!(one(&[(key, long.clone())]).is_err(), "{key}");
        }
        assert!(one(&[("x", Some(f64::NAN.to_variant()))]).is_err());
        assert!(one(&[("y", Some(f64::INFINITY.to_variant()))]).is_err());
        assert!(one(&[("width", Some(0.0.to_variant()))]).is_err());
        assert!(one(&[("height", Some((-1.0).to_variant()))]).is_err());
        assert!(one(&[("scale", Some(0.0.to_variant()))]).is_err());
        assert!(one(&[("scale", None)]).is_err());
        assert!(one(&[("connector", None)]).is_err());
        assert!(one(&[("connector", Some("".to_variant()))]).is_err());
        assert!(screens([screen("Meta-0", &[]), screen("Meta-0", &[])]).is_err());
        // A wrong type fails the whole message.
        assert!(one(&[("connector", Some(3.0.to_variant()))]).is_err());
        assert!(one(&[("width", Some(1600u32.to_variant()))]).is_err());
        assert!(one(&[("primary", Some("yes".to_variant()))]).is_err());
        let good_and_bad = [
            screen("Meta-0", &[]),
            screen("Meta-1", &[("height", Some(f64::NAN.to_variant()))]),
        ];
        assert!(screens(good_and_bad).is_err());
    }

    const APP: &str = "/com/perkelelabs/PyTTY";

    #[test]
    fn window_paths() {
        assert_eq!(window_path(APP, 3), "/com/perkelelabs/PyTTY/window/3");
        assert_eq!(gtk_id_of(APP, &window_path(APP, 3)), Some(3));
        assert_eq!(gtk_id_of("/org/other/App", &window_path(APP, 3)), None);
        assert_eq!(gtk_id_of(APP, "/org/other/App/window/3"), None);
        assert_eq!(gtk_id_of(APP, "/com/perkelelabs/PyTTY/window/+3"), None);
        assert_eq!(gtk_id_of(APP, "/com/perkelelabs/PyTTY/window/"), None);
        assert_eq!(gtk_id_of(APP, "/com/perkelelabs/PyTTY/windows/3"), None);
    }

    /// A valid normal `WindowFrame` with `changes` over its keys (`None` removes the key).
    fn frame(
        changes: &[(&str, Option<glib::Variant>)],
    ) -> Result<((Key, WindowId), PlaceReport), String> {
        let dict = glib::VariantDict::new(None);
        dict.insert("window", "/com/perkelelabs/PyTTY/window/1");
        dict.insert("screen", "Meta-1");
        dict.insert("state", "normal");
        for (key, value) in [
            ("x", 100.0),
            ("y", 50.5),
            ("width", 912.0),
            ("height", 582.0),
        ] {
            dict.insert(key, value);
        }
        for (key, value) in changes {
            match value {
                Some(value) => dict.insert_value(key, value),
                None => {
                    dict.remove(key);
                }
            }
        }
        // Window 1 and the hotkey window 2 are open.
        let windows = [(1, WindowId::from_raw(5)), (2, WindowId::from_raw(6))];
        let connectors = ["Meta-0".to_owned(), "Meta-1".to_owned()];
        parse_frame(
            &dict.end(),
            |path| window_at(APP, path, &windows, Some(2)),
            &connectors,
        )
    }

    /// The state, the frame and `placed` of a valid frame.
    fn shell(
        changes: &[(&str, Option<glib::Variant>)],
    ) -> (WindowState, Option<WindowFrame>, bool) {
        match frame(changes).unwrap().1 {
            PlaceReport::Shell {
                state,
                frame,
                placed,
                ..
            } => (state, frame, placed),
            report => panic!("{report:?}"),
        }
    }

    #[test]
    fn valid_frames() {
        assert_eq!(
            frame(&[("placed", Some(true.to_variant()))]),
            Ok((
                (1, WindowId::from_raw(5)),
                PlaceReport::Shell {
                    connector: "Meta-1".into(),
                    state: WindowState::Normal,
                    frame: Some(WindowFrame {
                        x: 100.0,
                        y: 50.5,
                        width: 912.0,
                        height: 582.0
                    }),
                    placed: true,
                    workspace: None,
                    all_workspaces: false,
                    minimized: false,
                }
            ))
        );
        // No `placed`: a report, not a confirmation.
        assert!(!shell(&[]).2);
        let edges = frame(&[
            ("x", Some(32767.0.to_variant())),
            ("y", Some((-32767.0).to_variant())),
            ("width", Some(1.0.to_variant())),
            ("height", Some(32767.0.to_variant())),
        ]);
        assert!(edges.is_ok());
        // Another state: the frame is not read.
        let maximized = shell(&[
            ("state", Some("maximized".to_variant())),
            ("width", Some(0.0.to_variant())),
        ]);
        assert_eq!(maximized, (WindowState::Maximized, None, false));
        let fullscreen = shell(&[("state", Some("fullscreen".to_variant())), ("x", None)]);
        assert_eq!(fullscreen.0, WindowState::Fullscreen);
        // Tiled, or maximized in one direction: only the screen counts.
        let other = shell(&[("state", Some("other".to_variant()))]);
        assert_eq!(other, (WindowState::Normal, None, false));
        // The workspace and the minimized state of an extension of VERSION 5.
        let desk = |changes: &[(&str, Option<glib::Variant>)]| match frame(changes) {
            Ok((
                _,
                PlaceReport::Shell {
                    workspace,
                    all_workspaces,
                    minimized,
                    ..
                },
            )) => (workspace, all_workspaces, minimized),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            desk(&[
                ("workspace", Some(3u32.to_variant())),
                ("minimized", Some(true.to_variant())),
                ("all_workspaces", Some(false.to_variant())),
            ]),
            (Some(3), false, true)
        );
        assert_eq!(
            desk(&[("all_workspaces", Some(true.to_variant()))]),
            (None, true, false)
        );
    }

    #[test]
    fn invalid_frames() {
        let path = |p: &str| Some(p.to_variant());
        assert!(frame(&[("window", path("/com/perkelelabs/PyTTY/window/7"))]).is_err());
        // The hotkey window.
        assert!(frame(&[("window", path("/com/perkelelabs/PyTTY/window/2"))]).is_err());
        assert!(frame(&[("window", path("/org/other/App/window/1"))]).is_err());
        assert!(frame(&[("window", None)]).is_err());
        assert!(frame(&[("screen", path("Meta-2"))]).is_err());
        assert!(frame(&[("screen", None)]).is_err());
        assert!(frame(&[("state", path("minimized"))]).is_err());
        assert!(frame(&[("state", None)]).is_err());
        assert!(frame(&[("width", None)]).is_err());
        assert!(frame(&[("width", Some(0.0.to_variant()))]).is_err());
        assert!(frame(&[("width", Some(32768.0.to_variant()))]).is_err());
        assert!(frame(&[("height", Some(0.5.to_variant()))]).is_err());
        assert!(frame(&[("x", Some((-32768.0).to_variant()))]).is_err());
        assert!(frame(&[("y", Some(32768.0.to_variant()))]).is_err());
        assert!(frame(&[("x", Some(f64::NAN.to_variant()))]).is_err());
        assert!(frame(&[("y", Some(f64::INFINITY.to_variant()))]).is_err());
        // A wrong type fails the whole message.
        assert!(frame(&[("x", Some(100i32.to_variant()))]).is_err());
        assert!(frame(&[("placed", Some(1u32.to_variant()))]).is_err());
        assert!(frame(&[("workspace", Some((-1i32).to_variant()))]).is_err());
        assert!(frame(&[("workspace", Some(1.0.to_variant()))]).is_err());
        assert!(frame(&[("minimized", Some(1u32.to_variant()))]).is_err());
        assert!(frame(&[("all_workspaces", Some("yes".to_variant()))]).is_err());
    }

    #[test]
    fn target_content() {
        use WindowState::{Fullscreen, Maximized, Normal};
        // The keys of the target, each with the type of its value.
        let keys = |state, screen: Option<&str>, position, size| {
            let target = Target {
                state,
                screen: screen.map(Into::into),
                position,
                size,
                ..Target::normal()
            };
            names(&target)
        };
        fn names(target: &Target) -> String {
            let variant = target_variant(target);
            assert_eq!(variant.type_().as_str(), "a{sv}");
            let mut keys: Vec<String> = variant
                .iter()
                .map(|entry| {
                    let value = entry.child_value(1).as_variant().unwrap();
                    format!("{} {}", entry.child_value(0).str().unwrap(), value.type_())
                })
                .collect();
            keys.sort();
            keys.join(", ")
        }
        assert_eq!(keys(Fullscreen, None, None, None), "state s");
        assert_eq!(
            keys(Maximized, Some("DP-6"), None, None),
            "screen s, state s"
        );
        let at = keys(Normal, Some("DP-6"), Some((200.0, 150.0)), None);
        assert_eq!(at, "screen s, state s, x d, y d");
        let sized = keys(Normal, None, None, Some((1072.0, 670.0)));
        assert_eq!(sized, "height d, state s, width d");
        let all = target_variant(&Target {
            state: Normal,
            screen: Some("DP-6".into()),
            position: Some((200.0, 150.5)),
            size: Some((1072.0, 670.0)),
            ..Target::normal()
        });
        let all = glib::VariantDict::new(Some(&all));
        assert_eq!(all.lookup::<String>("state").unwrap().unwrap(), "normal");
        assert_eq!(all.lookup::<String>("screen").unwrap().unwrap(), "DP-6");
        assert_eq!(all.lookup::<f64>("y").unwrap(), Some(150.5));
        assert_eq!(all.lookup::<f64>("width").unwrap(), Some(1072.0));
        // A restored window that opens: the workspace, the minimized state, the order and
        // the focus; false and absent values are not sent.
        let restored = Target {
            workspace: Some(2),
            minimized: true,
            stack: Some(Stack {
                order: 1,
                focus: true,
            }),
            ..Target::normal()
        };
        assert_eq!(
            names(&restored),
            "focus b, minimized b, order u, state s, workspace u"
        );
        let dict = glib::VariantDict::new(Some(&target_variant(&restored)));
        assert_eq!(dict.lookup::<u32>("workspace").unwrap(), Some(2));
        assert_eq!(dict.lookup::<u32>("order").unwrap(), Some(1));
        let sticky = Target {
            all_workspaces: true,
            stack: Some(Stack {
                order: 0,
                focus: false,
            }),
            ..Target::normal()
        };
        assert_eq!(names(&sticky), "all_workspaces b, order u, state s");
    }

    #[test]
    fn the_extension_knows_each_key_of_a_target() {
        // frame.js lists the keys that make a new target (sameTarget).
        let frame_js = FILES[2].1;
        for key in [
            "state",
            "screen",
            "x",
            "y",
            "width",
            "height",
            "workspace",
            "all_workspaces",
            "minimized",
            "order",
            "focus",
        ] {
            assert!(frame_js.contains(&format!("'{key}'")), "{key}");
        }
    }

    #[test]
    fn windows_content() {
        assert_eq!(windows_reply(0, &[]).type_().as_str(), "(uaa{sv})");
        let target = Target {
            state: WindowState::Maximized,
            ..Target::normal()
        };
        let reply = windows_reply(
            7,
            &[
                ("/com/perkelelabs/PyTTY/window/1".into(), None),
                ("/com/perkelelabs/PyTTY/window/3".into(), Some(target)),
            ],
        );
        assert_eq!(reply.type_().as_str(), "(uaa{sv})");
        assert_eq!(reply.child_value(0).get::<u32>(), Some(7));
        let windows = reply.child_value(1);
        let first = glib::VariantDict::new(Some(&windows.child_value(0)));
        assert_eq!(
            first.lookup::<String>("window").unwrap().unwrap(),
            "/com/perkelelabs/PyTTY/window/1"
        );
        assert!(!first.contains("target"));
        let second = glib::VariantDict::new(Some(&windows.child_value(1)));
        let target = second.lookup_value("target", None).unwrap();
        assert_eq!(target.type_().as_str(), "a{sv}");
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
        // The names belong to the application id.
        let app_path = format!("/{}", crate::APP_ID.replace('.', "/"));
        assert_eq!(OBJECT_PATH, format!("{app_path}/ShellExtension"));
        assert_eq!(INTERFACE, format!("{}.ShellExtension", crate::APP_ID));
        assert!(INTROSPECTION.contains(&format!("<interface name=\"{INTERFACE}\">")));
    }
}
