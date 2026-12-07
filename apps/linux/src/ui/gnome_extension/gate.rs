//! The show gate of the terminal windows (issue #35, step 9): with kukka's GNOME Shell
//! extension active, kukka gives each terminal window a target and shows the window only
//! after the extension has it (`Applied`), or at a limit (D5 of the plan: 250 ms from the
//! activation at a cold start, 100 ms for a later window). At a cold start it waits up to
//! 250 ms for the screens of the extension when the extension was there in the run before
//! (the state file).
//!
//! Pure: the time is an argument (ms of `glib::monotonic_time`) and each event returns the
//! effects that `gnome_extension.rs` runs. It never calls GTK, D-Bus or the core.

use std::collections::BTreeMap;

use kukka_core::window_placement::{Stack, WindowTarget};
use kukka_core::workspace::WindowState;
use log::Level;

use crate::ui::window::state_name;

/// A window: its GTK id, the last part of its object path. A window from a tab that leaves
/// its window has it before the core gives it a `WindowId`.
pub type Key = u32;

/// The limits of D5: the rest of these ms from the activation at a cold start...
pub const COLD_LIMIT_MS: u64 = 250;
/// ... and these ms for a window that opens later.
pub const LATER_LIMIT_MS: u64 = 100;
/// A target that the extension did not confirm in this time goes (a defect in the
/// extension must not make the core ignore the reports of a window for ever).
pub const TARGET_MAX_MS: u64 = 2000;
/// The content of the state file: the contract of the extension that greeted.
pub const CONTRACT: u32 = 3;

/// The first `VERSION` of the extension that puts a restored window on its workspace,
/// minimized and in its order before it shows (spike S6 of issue #43).
pub const QUIET_VERSION: u32 = 5;
// This kukka ships an extension that places a restored window before it shows.
const _: () = assert!(QUIET_VERSION <= super::VERSION);

/// Where the extension puts a terminal window: the `target` of `GetWindows`. With no screen
/// it takes the screen with the pointer, with no position it centres the window with a
/// cascade, with no size the window keeps its size. The workspace, `all_workspaces` and
/// `minimized` apply only to a window that has not shown; `stack` is for a restored window.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub state: WindowState,
    pub screen: Option<String>,
    pub position: Option<(f64, f64)>,
    pub size: Option<(f64, f64)>,
    pub workspace: Option<u32>,
    pub all_workspaces: bool,
    pub minimized: bool,
    pub stack: Option<Stack>,
}

impl Target {
    /// The target of a window that a tab leaves for (O7): normal, with its own size, centred
    /// on the screen with the pointer.
    pub fn normal() -> Self {
        Self {
            state: WindowState::Normal,
            screen: None,
            position: None,
            size: None,
            workspace: None,
            all_workspaces: false,
            minimized: false,
            stack: None,
        }
    }
}

/// The target for the target of the core. A place with a screen names its connector, and
/// its frame gives the position and the size; with no screen only the size. A window that
/// opens full screen (`opening`) gets no screen and no frame: kukka asks GTK for full screen
/// on the monitor itself (`fullscreen_on_monitor`), and the extension does not move it. The
/// workspace, the minimized state and the stack go as they are.
pub fn target_of(target: &WindowTarget, opening: bool) -> Target {
    let place = &target.place;
    let state = place.state;
    let desk = Target {
        state,
        workspace: place.workspace,
        all_workspaces: place.all_workspaces,
        minimized: place.minimized,
        stack: target.stack,
        ..Target::normal()
    };
    if opening && state == WindowState::Fullscreen {
        return desk;
    }
    let screen = place.screen.as_ref().map(|s| s.connector.clone());
    let frame = place.frame;
    Target {
        position: frame.filter(|_| screen.is_some()).map(|f| (f.x, f.y)),
        size: frame.map(|f| (f.width, f.height)),
        screen,
        ..desk
    }
}

/// What the frontend does for the gate.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// The first activation: restore the session (else one new window). Not
    /// `from_extension`: first give the core the GDK monitors. `forget`: the saved places
    /// lose their screens (A5 of the plan, and each start on a desktop with no extension).
    FirstWindows {
        from_extension: bool,
        forget: bool,
    },
    /// One for each activation that came while the gate waited.
    OpenWindow,
    /// Present the window.
    Show(Key),
    /// Show the window with no activation: an activation would take a restored window to
    /// the workspace in use, unminimize it and raise it. The extension gives the focus.
    Map(Key),
    /// The window no longer waits for a target: tell the core.
    Cancelled(Key),
    /// Send `WindowsChanged` with this serial.
    Emit(u32),
    /// Call [`Gate::tick`] at this time.
    Timer(u64),
    /// Write the state file with this contract, or remove it.
    File(Option<u32>),
    Log(Level, String),
}

/// What a `WindowFrame` with `placed` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    /// The confirmation of the window's target: it goes.
    Accept,
    /// The extension sent it before it had the window's present target: not a confirmation.
    Stale,
    /// The window has no target (a second confirmation of one target, or a window that kukka
    /// showed without one).
    NoTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// No activation yet.
    Before,
    /// The first activation waits for the screens of the extension.
    Waiting {
        since: u64,
    },
    /// The first windows open: they share the limit of the activation at `since`.
    Opening {
        since: u64,
    },
    Done,
}

/// A window that kukka has not shown yet: it shows at `limit` at the latest, `wait` ms after
/// it began to wait.
#[derive(Clone, Copy, Debug)]
struct Held {
    key: Key,
    limit: u64,
    wait: u64,
}

pub struct Gate {
    /// This desktop serves the object of the extension.
    used: bool,
    /// The state file had the contract at the start.
    expected: bool,
    /// What the state file has now.
    file: Option<u32>,
    /// A `Hello` of contract 3 is in effect.
    peer: bool,
    /// The `VERSION` of that extension.
    version: u32,
    /// A valid `Screens` came from this peer.
    screens: bool,
    start: Start,
    /// The time of the first activation, for the log.
    activated: Option<u64>,
    /// Activations that came while the gate waited.
    more: usize,
    /// The serial of the list, the last one sent in `WindowsChanged`, the last `Applied`.
    serial: u32,
    emitted: u32,
    acked: u32,
    /// The target of each window, its serial and the time it was set.
    targets: BTreeMap<Key, (Target, u32, u64)>,
    held: Vec<Held>,
}

impl Gate {
    /// `used`: this desktop serves the object (GNOME on Wayland). `file`: the contract in the
    /// state file at the start, read only where `used`.
    pub fn new(used: bool, file: Option<u32>) -> Self {
        Self {
            used,
            expected: used && file == Some(CONTRACT),
            file,
            peer: false,
            version: 0,
            screens: false,
            start: Start::Before,
            activated: None,
            more: 0,
            serial: 0,
            emitted: 0,
            acked: 0,
            targets: BTreeMap::new(),
            held: Vec::new(),
        }
    }

    /// kukka gives targets only while an extension of contract 3 greeted and sent its
    /// screens.
    pub fn wants_target(&self) -> bool {
        self.peer && self.screens
    }

    pub fn serial(&self) -> u32 {
        self.serial
    }

    /// Whether the first windows wait for the extension: no window is open yet.
    pub fn waiting(&self) -> bool {
        matches!(self.start, Start::Waiting { .. })
    }

    pub fn target(&self, key: Key) -> Option<&Target> {
        self.targets.get(&key).map(|(target, ..)| target)
    }

    pub fn is_held(&self, key: Key) -> bool {
        self.held.iter().any(|h| h.key == key)
    }

    /// An activation that is not the start of the hotkey window. The first one opens the
    /// first windows: at once with the screens of the extension or with no extension
    /// expected, else after the wait for the extension.
    pub fn activate(&mut self, now: u64) -> Vec<Effect> {
        match self.start {
            Start::Before => {
                self.activated = Some(now);
                let from_extension = self.wants_target();
                if self.expected && !from_extension {
                    self.start = Start::Waiting { since: now };
                    return vec![Effect::Timer(now + COLD_LIMIT_MS)];
                }
                self.start = Start::Opening { since: now };
                vec![Effect::FirstWindows {
                    from_extension,
                    // No extension in the run before and none greeted yet (A5), or none on
                    // this desktop at all (G3).
                    forget: !self.used || (self.file.is_none() && !self.peer),
                }]
            }
            Start::Waiting { .. } => {
                self.more += 1;
                Vec::new()
            }
            Start::Opening { .. } | Start::Done => vec![Effect::OpenWindow],
        }
    }

    /// A `Hello` of contract 3: the extension sends its screens before a window gets a
    /// target, and says `Applied` again.
    pub fn hello(&mut self, now: u64, version: u32, shell: &str) -> Vec<Effect> {
        self.peer = true;
        self.version = version;
        self.screens = false;
        self.acked = 0;
        let after = self.after(now);
        let mut effects = vec![info(format!(
            "extension: hello version {version} shell {shell}, {after}"
        ))];
        if self.file != Some(CONTRACT) {
            self.file = Some(CONTRACT);
            effects.push(Effect::File(Some(CONTRACT)));
        }
        effects
    }

    /// A valid `Screens` of the peer, with these connectors. The caller gave the list to
    /// the core first, so that the first windows open on it.
    pub fn screens(&mut self, now: u64, connectors: &[String]) -> Vec<Effect> {
        self.screens = true;
        let mut effects = vec![info(format!(
            "extension: screens {} ({}), {}",
            connectors.len(),
            connectors.join(", "),
            self.after(now)
        ))];
        if let Start::Waiting { since } = self.start {
            self.start = Start::Opening { since };
            effects.push(Effect::FirstWindows {
                from_extension: true,
                forget: false,
            });
            effects.extend(self.waited());
        }
        effects
    }

    /// An [`Effect::OpenWindow`] for each activation that came during the wait.
    fn waited(&mut self) -> Vec<Effect> {
        vec![Effect::OpenWindow; std::mem::take(&mut self.more)]
    }

    /// The frontend ran [`Effect::FirstWindows`].
    pub fn first_windows_done(&mut self) -> Vec<Effect> {
        self.start = Start::Done;
        self.flush()
    }

    /// A terminal window opens with `target`. Returns whether the gate holds it; else the
    /// frontend shows it now, and it has no target.
    pub fn open(&mut self, key: Key, target: Target, now: u64) -> (bool, Vec<Effect>) {
        if !self.wants_target() {
            return (false, Vec::new());
        }
        self.serial += 1;
        let mut effects = vec![info(target_line(key, &target, self.serial))];
        self.targets.insert(key, (target, self.serial, now));
        let (limit, wait) = match self.start {
            Start::Opening { since } => (since + COLD_LIMIT_MS, COLD_LIMIT_MS),
            _ => (now + LATER_LIMIT_MS, LATER_LIMIT_MS),
        };
        self.held.push(Held { key, limit, wait });
        effects.extend([Effect::Timer(limit), Effect::Timer(now + TARGET_MAX_MS)]);
        (true, effects)
    }

    /// The core got a list of screens (T1): `list` has each terminal window that was open
    /// then, with its new target or none. A new or replaced target gets the next serial; a
    /// held window that loses its target shows.
    pub fn retarget(&mut self, list: &[(Key, Option<Target>)], now: u64) -> Vec<Effect> {
        let next = self.serial + 1;
        let mut effects = Vec::new();
        for (key, target) in list {
            match target {
                Some(target) => {
                    effects.push(info(target_line(*key, target, next)));
                    self.targets.insert(*key, (target.clone(), next, now));
                }
                None => {
                    effects.extend(self.cancel(*key, Some("its screen is not connected")));
                    if self.release(*key) {
                        effects.push(Effect::Show(*key));
                    }
                }
            }
        }
        if !effects.is_empty() {
            self.serial = next;
        }
        if list.iter().any(|(_, target)| target.is_some()) {
            effects.push(Effect::Timer(now + TARGET_MAX_MS));
        }
        effects
    }

    /// The end of a turn that can change targets: one `WindowsChanged` for all its changes.
    pub fn flush(&mut self) -> Vec<Effect> {
        if self.serial == self.emitted {
            return Vec::new();
        }
        self.emitted = self.serial;
        vec![Effect::Emit(self.serial)]
    }

    /// `Applied` of the peer: it has the list of `serial` (at most the newest one). Each
    /// held window whose target is in that list shows.
    pub fn applied(&mut self, serial: u32, now: u64) -> Vec<Effect> {
        self.acked = self.acked.max(serial.min(self.serial));
        let (acked, targets) = (self.acked, &self.targets);
        let (shown, held): (Vec<Held>, Vec<Held>) = self.held.iter().partition(|h| {
            targets
                .get(&h.key)
                .is_none_or(|(_, serial, _)| *serial <= acked)
        });
        self.held = held;
        if shown.is_empty() {
            return Vec::new();
        }
        let line = format!(
            "extension: applied {serial}, {} windows shown, {}",
            shown.len(),
            self.after(now)
        );
        let mut effects = vec![info(line)];
        let quiet = |key| {
            self.version >= QUIET_VERSION
                && targets.get(&key).is_some_and(|(t, ..)| t.stack.is_some())
        };
        effects.extend(shown.iter().map(|h| {
            if quiet(h.key) {
                Effect::Map(h.key)
            } else {
                Effect::Show(h.key)
            }
        }));
        effects
    }

    /// A `WindowFrame` with `placed` for the window `key` (G2): the confirmation of its
    /// target only when the extension had the list of that target before it sent it.
    pub fn confirmed(&mut self, key: Key) -> Confirmation {
        match self.targets.get(&key) {
            None => Confirmation::NoTarget,
            Some((_, serial, _)) if *serial <= self.acked => {
                self.targets.remove(&key);
                Confirmation::Accept
            }
            Some(_) => Confirmation::Stale,
        }
    }

    /// A timer of [`Effect::Timer`]. Idempotent: the wait of a cold start ends, a held window
    /// at its limit shows, a target that waited too long goes.
    pub fn tick(&mut self, now: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Start::Waiting { since } = self.start
            && now >= since + COLD_LIMIT_MS
        {
            self.start = Start::Opening { since };
            let missing = if self.peer { "screens" } else { "greeting" };
            let line = format!("extension: no {missing} in {COLD_LIMIT_MS} ms");
            effects.push(Effect::Log(Level::Warn, line));
            effects.push(Effect::FirstWindows {
                from_extension: false,
                forget: false,
            });
            effects.extend(self.waited());
            // The extension is gone: the next start forgets the screens (A5).
            if !self.peer {
                self.file = None;
                effects.push(Effect::File(None));
            }
        }
        let (due, held): (Vec<Held>, Vec<Held>) = self.held.iter().partition(|h| h.limit <= now);
        self.held = held;
        if let Some(first) = due.first() {
            let keys: Vec<String> = due.iter().map(|h| h.key.to_string()).collect();
            let line = format!(
                "window {}: shown without the extension after {} ms (limit {} ms)",
                keys.join(", "),
                now - (first.limit - first.wait),
                first.wait
            );
            effects.push(Effect::Log(Level::Warn, line));
            for h in &due {
                effects.push(Effect::Show(h.key));
                // G1: the target stays while the extension is there, which then applies it
                // to the window that shows (one jump). With no extension it goes.
                if !self.peer {
                    effects.extend(self.cancel(h.key, None));
                }
            }
        }
        let old: Vec<Key> = self
            .targets
            .iter()
            .filter(|(key, (.., set))| set + TARGET_MAX_MS <= now && !self.is_held(**key))
            .map(|(key, _)| *key)
            .collect();
        let reason = format!("no confirmation in {TARGET_MAX_MS} ms");
        for key in old {
            effects.extend(self.cancel(key, Some(&reason)));
        }
        if effects.iter().any(|e| matches!(e, Effect::Cancelled(_))) {
            self.serial += 1;
        }
        effects
    }

    /// `Goodbye`, or the peer left the bus: no target stays, each held window shows.
    pub fn gone(&mut self, _now: u64) -> Vec<Effect> {
        self.peer = false;
        self.screens = false;
        self.acked = 0;
        let mut effects = vec![info("extension: gone".to_owned())];
        let keys: Vec<Key> = self.targets.keys().copied().collect();
        for key in keys {
            effects.extend(self.cancel(key, None));
        }
        if effects.len() > 1 {
            self.serial += 1;
        }
        effects.extend(self.held.drain(..).map(|h| Effect::Show(h.key)));
        effects
    }

    /// The window closed.
    pub fn closed(&mut self, key: Key) {
        self.targets.remove(&key);
        self.release(key);
    }

    /// Removes the target of `key`, if it has one; the caller gives the list a new serial.
    /// `reason` for the log line, none where another line says it.
    fn cancel(&mut self, key: Key, reason: Option<&str>) -> Vec<Effect> {
        if self.targets.remove(&key).is_none() {
            return Vec::new();
        }
        let mut effects = vec![Effect::Cancelled(key)];
        if let Some(reason) = reason {
            effects.push(info(format!("window {key}: target cancelled ({reason})")));
        }
        effects
    }

    /// Ends the hold of `key`; whether it had one.
    fn release(&mut self, key: Key) -> bool {
        let before = self.held.len();
        self.held.retain(|h| h.key != key);
        self.held.len() != before
    }

    /// `<ms> ms after the activation`, or `before the activation`.
    fn after(&self, now: u64) -> String {
        match self.activated {
            Some(at) => format!("{} ms after the activation", now.saturating_sub(at)),
            None => "before the activation".to_owned(),
        }
    }
}

fn info(line: String) -> Effect {
    Effect::Log(Level::Info, line)
}

/// `window <key>: target <state> <connector|pointer> <x,y|centred> <w>x<h>|own size,
/// serial <n>`.
fn target_line(key: Key, target: &Target, serial: u32) -> String {
    let screen = target.screen.as_deref().unwrap_or("pointer");
    let position = target
        .position
        .map_or_else(|| "centred".to_owned(), |(x, y)| format!("{x},{y}"));
    let size = target
        .size
        .map_or_else(|| "own size".to_owned(), |(w, h)| format!("{w}x{h}"));
    let state = state_name(target.state);
    format!("window {key}: target {state} {screen} {position} {size}, serial {serial}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;
    use kukka_core::window_placement::{WindowPlace, WindowScreen};
    use kukka_core::workspace::WindowFrame;

    /// The effects but the log lines.
    fn acts(effects: Vec<Effect>) -> Vec<Effect> {
        effects
            .into_iter()
            .filter(|e| !matches!(e, Log(..)))
            .collect()
    }

    fn logs(effects: &[Effect]) -> Vec<String> {
        effects
            .iter()
            .filter_map(|e| match e {
                Log(_, line) => Some(line.clone()),
                _ => None,
            })
            .collect()
    }

    fn at(x: f64) -> Target {
        Target {
            state: WindowState::Normal,
            screen: Some("Meta-0".into()),
            position: Some((x, 150.0)),
            size: Some((1072.0, 670.0)),
            ..Target::normal()
        }
    }

    fn connectors() -> Vec<String> {
        vec!["Meta-0".into(), "Meta-1".into()]
    }

    /// The extension greeted and sent its screens before the activation at 0: the first
    /// windows open at once.
    fn greeted() -> Gate {
        greeted_by(3)
    }

    /// As [`greeted`], by an extension of `version`.
    fn greeted_by(version: u32) -> Gate {
        let mut gate = Gate::new(true, Some(CONTRACT));
        gate.hello(0, version, "50.6");
        gate.screens(0, &connectors());
        assert_eq!(
            acts(gate.activate(0)),
            [FirstWindows {
                from_extension: true,
                forget: false
            }]
        );
        gate
    }

    /// 1
    #[test]
    fn with_no_extension_expected_the_first_windows_open_at_once() {
        let first = |file| acts(Gate::new(true, file).activate(0));
        let gdk = |forget| FirstWindows {
            from_extension: false,
            forget,
        };
        assert_eq!(first(None), [gdk(true)]);
        assert_eq!(first(Some(2)), [gdk(false)]);
    }

    /// 2
    #[test]
    fn an_expected_extension_is_waited_for() {
        let mut gate = Gate::new(true, Some(CONTRACT));
        assert!(!gate.waiting());
        assert_eq!(acts(gate.activate(0)), [Timer(COLD_LIMIT_MS)]);
        assert!(gate.waiting());
        assert!(acts(gate.hello(3, 3, "50.6")).is_empty());
        assert_eq!(
            acts(gate.screens(5, &connectors())),
            [FirstWindows {
                from_extension: true,
                forget: false
            }]
        );
        assert!(!gate.waiting());
        assert_eq!(acts(gate.tick(COLD_LIMIT_MS)), []);
    }

    /// 3
    #[test]
    fn an_expected_extension_that_does_not_come() {
        let mut gate = Gate::new(true, Some(CONTRACT));
        gate.activate(0);
        assert_eq!(acts(gate.tick(COLD_LIMIT_MS - 1)), []);
        assert_eq!(
            acts(gate.tick(COLD_LIMIT_MS)),
            [
                FirstWindows {
                    from_extension: false,
                    forget: false
                },
                File(None)
            ]
        );
        assert_eq!(acts(gate.tick(COLD_LIMIT_MS + 1)), []);
    }

    /// 4
    #[test]
    fn a_greeting_with_no_screens_keeps_the_state_file() {
        let mut gate = Gate::new(true, Some(CONTRACT));
        gate.activate(0);
        gate.hello(10, 3, "46.0");
        assert_eq!(
            acts(gate.tick(COLD_LIMIT_MS)),
            [FirstWindows {
                from_extension: false,
                forget: false
            }]
        );
    }

    /// 5
    #[test]
    fn screens_before_the_activation_need_no_wait() {
        for file in [None, Some(CONTRACT)] {
            let mut gate = Gate::new(true, file);
            gate.hello(0, 3, "50.6");
            gate.screens(1, &connectors());
            assert_eq!(
                acts(gate.activate(2)),
                [FirstWindows {
                    from_extension: true,
                    forget: false
                }]
            );
        }
    }

    /// 6
    #[test]
    fn an_activation_while_the_gate_waits_opens_one_window_after_the_first() {
        let mut gate = Gate::new(true, Some(CONTRACT));
        gate.activate(0);
        assert_eq!(acts(gate.activate(20)), []);
        gate.hello(30, 3, "50.6");
        assert_eq!(
            acts(gate.screens(31, &connectors())),
            [
                FirstWindows {
                    from_extension: true,
                    forget: false
                },
                OpenWindow
            ]
        );
        gate.first_windows_done();
        assert_eq!(acts(gate.activate(40)), [OpenWindow]);
    }

    /// 7: C13
    #[test]
    fn one_applied_shows_the_windows_of_a_cold_start() {
        let mut gate = greeted();
        for key in 1..=3 {
            let (held, effects) = gate.open(key, at(key.into()), 10);
            assert!(held);
            assert_eq!(gate.targets[&key].1, key);
            assert!(acts(effects).contains(&Timer(COLD_LIMIT_MS)));
        }
        assert_eq!(gate.flush(), [Emit(3)]);
        assert_eq!(gate.flush(), []);
        assert_eq!(gate.first_windows_done(), []);
        assert_eq!(acts(gate.applied(3, 60)), [Show(1), Show(2), Show(3)]);
        assert!(!gate.is_held(2));
    }

    /// 8
    #[test]
    fn applied_shows_the_windows_of_its_serial_and_older() {
        let mut gate = greeted();
        for key in 1..=3 {
            gate.open(key, at(0.0), 10);
        }
        assert_eq!(acts(gate.applied(2, 60)), [Show(1), Show(2)]);
        assert!(gate.is_held(3));
        // An `Applied` of a list that kukka never sent counts as the newest.
        assert_eq!(acts(gate.applied(99, 61)), [Show(3)]);
        assert_eq!(gate.acked, 3);
    }

    /// S6 of the restart: a restored window (a target with a stack) that an extension of
    /// VERSION 5 applied maps with no activation, so it stays on its workspace, minimized and
    /// in its order. Each other window shows with an activation.
    #[test]
    fn an_applied_restored_window_maps_with_no_activation() {
        let restored = |key: Key| Target {
            stack: Some(Stack {
                order: key - 1,
                focus: key == 2,
            }),
            ..at(0.0)
        };
        let mut gate = greeted_by(QUIET_VERSION);
        gate.open(1, restored(1), 10);
        gate.open(2, restored(2), 10);
        gate.open(3, at(0.0), 10);
        assert_eq!(acts(gate.applied(3, 60)), [Map(1), Map(2), Show(3)]);
        // An older extension does not know the workspace and the order.
        let mut gate = greeted_by(QUIET_VERSION - 1);
        gate.open(1, restored(1), 10);
        assert_eq!(acts(gate.applied(1, 60)), [Show(1)]);
        // At the limit the extension did not apply the target: an activation.
        let mut gate = greeted_by(QUIET_VERSION);
        gate.open(1, restored(1), 10);
        assert_eq!(acts(gate.tick(10_000))[0], Show(1));
    }

    /// 9
    #[test]
    fn the_limits_of_a_cold_start_and_of_a_later_window() {
        let mut gate = greeted();
        let (_, effects) = gate.open(1, at(0.0), 120);
        assert!(effects.contains(&Timer(COLD_LIMIT_MS)));
        gate.applied(1, 130);
        gate.first_windows_done();
        let (_, effects) = gate.open(2, at(0.0), 1000);
        assert!(effects.contains(&Timer(1000 + LATER_LIMIT_MS)));
        assert_eq!(acts(gate.tick(1000 + LATER_LIMIT_MS - 1)), []);
        assert_eq!(acts(gate.tick(1000 + LATER_LIMIT_MS)), [Show(2)]);
    }

    /// 10: G1
    #[test]
    fn at_the_limit_the_window_shows_and_keeps_its_target_while_the_extension_is_there() {
        let mut gate = greeted();
        gate.open(1, at(0.0), 10);
        let effects = gate.tick(COLD_LIMIT_MS);
        assert_eq!(
            logs(&effects),
            ["window 1: shown without the extension after 250 ms (limit 250 ms)"]
        );
        assert!(effects.iter().any(|e| matches!(e, Log(Level::Warn, _))));
        assert_eq!(acts(effects), [Show(1)]);
        assert!(gate.target(1).is_some());
        gate.first_windows_done();
        // With no extension the target goes, and the list has a new serial.
        gate.open(2, at(0.0), 300);
        gate.peer = false;
        assert_eq!(acts(gate.tick(400)), [Show(2), Cancelled(2)]);
        assert_eq!(gate.target(2), None);
        assert_eq!(gate.flush(), [Emit(3)]);
    }

    /// 11
    #[test]
    fn no_target_without_an_extension_that_sent_its_screens() {
        let mut gate = Gate::new(true, None);
        gate.activate(0);
        assert_eq!(gate.open(1, at(0.0), 5), (false, vec![]));
        gate.hello(10, 3, "50.6");
        assert_eq!(gate.open(2, at(0.0), 15), (false, vec![]));
        assert_eq!(gate.target(2), None);
        assert_eq!(gate.flush(), []);
        gate.screens(20, &connectors());
        assert!(gate.open(3, at(0.0), 25).0);
    }

    /// 12: G2
    #[test]
    fn a_new_target_needs_the_applied_of_its_serial() {
        let mut gate = greeted();
        gate.open(1, at(0.0), 10);
        gate.flush();
        gate.retarget(&[(1, Some(at(50.0)))], 11);
        assert_eq!(gate.target(1), Some(&at(50.0)));
        assert_eq!(gate.flush(), [Emit(2)]);
        assert_eq!(acts(gate.applied(1, 12)), []);
        assert_eq!(acts(gate.applied(2, 13)), [Show(1)]);
    }

    /// 13
    #[test]
    fn a_list_with_no_target_for_a_window_cancels_it() {
        let mut gate = greeted();
        gate.first_windows_done();
        gate.open(1, at(0.0), 10);
        gate.applied(1, 11);
        gate.open(2, at(0.0), 20);
        let effects = acts(gate.retarget(&[(1, None), (2, None), (3, None)], 30));
        assert_eq!(effects, [Cancelled(1), Cancelled(2), Show(2)]);
        assert_eq!(gate.flush(), [Emit(3)]);
        // A list that changes nothing has no new serial.
        assert_eq!(acts(gate.retarget(&[(1, None)], 31)), []);
        assert_eq!(gate.flush(), []);
    }

    /// 14
    #[test]
    fn a_confirmation_counts_after_the_applied_of_its_target() {
        let mut gate = greeted();
        gate.open(1, at(0.0), 10);
        gate.applied(1, 11);
        gate.retarget(&[(1, Some(at(50.0)))], 20);
        // Sent before the extension had the list of serial 2.
        assert_eq!(gate.confirmed(1), Confirmation::Stale);
        gate.applied(2, 21);
        assert_eq!(gate.confirmed(1), Confirmation::Accept);
        assert_eq!(gate.target(1), None);
        assert_eq!(gate.confirmed(1), Confirmation::NoTarget);
    }

    /// 15
    #[test]
    fn when_the_extension_goes_each_target_goes_and_each_window_shows() {
        let mut gate = greeted();
        gate.open(1, at(0.0), 10);
        gate.applied(1, 11);
        gate.open(2, at(0.0), 12);
        let effects = gate.gone(20);
        assert_eq!(logs(&effects), ["extension: gone"]);
        assert_eq!(acts(effects), [Cancelled(1), Cancelled(2), Show(2)]);
        assert_eq!(gate.acked, 0);
        assert_eq!(gate.flush(), [Emit(3)]);
        gate.hello(30, 3, "50.6");
        assert!(!gate.open(3, at(0.0), 31).0);
        gate.screens(32, &connectors());
        assert!(gate.open(4, at(0.0), 33).0);
    }

    /// 16
    #[test]
    fn a_target_that_is_never_confirmed_goes() {
        let mut gate = greeted();
        gate.first_windows_done();
        let (_, effects) = gate.open(1, at(0.0), 100);
        assert!(effects.contains(&Timer(100 + TARGET_MAX_MS)));
        gate.applied(1, 110);
        gate.retarget(&[(2, Some(at(0.0)))], 1000);
        assert_eq!(acts(gate.tick(100 + TARGET_MAX_MS - 1)), []);
        let effects = gate.tick(100 + TARGET_MAX_MS);
        assert_eq!(
            logs(&effects),
            ["window 1: target cancelled (no confirmation in 2000 ms)"]
        );
        assert_eq!(acts(effects), [Cancelled(1)]);
        assert!(gate.target(2).is_some());
        // A held window shows at its limit first: its target is not in a hold.
        gate.open(3, at(0.0), 5000);
        assert_eq!(
            acts(gate.tick(5000 + TARGET_MAX_MS)),
            [Show(3), Cancelled(2), Cancelled(3)]
        );
    }

    /// 17
    #[test]
    fn the_target_of_each_opening() {
        use WindowState::{Fullscreen, Maximized, Normal};
        let screen = WindowScreen {
            connector: "DP-6".into(),
            ..WindowScreen::default()
        };
        let frame = WindowFrame {
            x: 200.0,
            y: 150.5,
            width: 1072.0,
            height: 670.0,
        };
        let place = |state, screen: Option<&WindowScreen>, frame| WindowPlace {
            state,
            frame,
            screen: screen.cloned(),
            ..WindowPlace::default()
        };
        let target = |state, screen: Option<&str>, position, size| Target {
            state,
            screen: screen.map(Into::into),
            position,
            size,
            ..Target::normal()
        };
        let target_of = |place: &WindowPlace, opening| {
            let target = WindowTarget {
                place: place.clone(),
                stack: None,
            };
            target_of(&target, opening)
        };
        let (xy, wh) = (Some((200.0, 150.5)), Some((1072.0, 670.0)));
        for state in [Normal, Maximized] {
            assert_eq!(
                target_of(&place(state, Some(&screen), Some(frame)), true),
                target(state, Some("DP-6"), xy, wh)
            );
        }
        // O3 to O8: the screen with the pointer, centred.
        assert_eq!(
            target_of(&place(Maximized, None, Some(frame)), true),
            target(Maximized, None, None, wh)
        );
        assert_eq!(target_of(&WindowPlace::default(), true), Target::normal());
        assert_eq!(
            target_of(&place(Normal, Some(&screen), None), true),
            target(Normal, Some("DP-6"), None, None)
        );
        // Full screen at the opening: GTK has the monitor.
        assert_eq!(
            target_of(&place(Fullscreen, Some(&screen), Some(frame)), true),
            target(Fullscreen, None, None, None)
        );
        // A home place of T1 for a window that shows has each key.
        assert_eq!(
            target_of(&place(Fullscreen, Some(&screen), Some(frame)), false),
            target(Fullscreen, Some("DP-6"), xy, wh)
        );
    }

    /// 19
    #[test]
    fn the_log_lines() {
        let mut gate = Gate::new(true, Some(CONTRACT));
        assert_eq!(
            logs(&gate.hello(0, 3, "50.6")),
            ["extension: hello version 3 shell 50.6, before the activation"]
        );
        gate.activate(100);
        assert_eq!(
            logs(&gate.screens(101, &connectors())),
            ["extension: screens 2 (Meta-0, Meta-1), 1 ms after the activation"]
        );
        let target = Target {
            state: WindowState::Maximized,
            ..at(200.0)
        };
        assert_eq!(
            logs(&gate.open(7, target, 120).1),
            ["window 7: target maximized Meta-0 200,150 1072x670, serial 1"]
        );
        assert_eq!(
            logs(&gate.open(8, Target::normal(), 121).1),
            ["window 8: target normal pointer centred own size, serial 2"]
        );
        assert_eq!(
            logs(&gate.applied(2, 160)),
            ["extension: applied 2, 2 windows shown, 60 ms after the activation"]
        );
        assert_eq!(logs(&gate.applied(2, 161)), Vec::<String>::new());
        gate.open(9, at(0.0), 170);
        gate.open(10, at(0.0), 171);
        assert_eq!(
            logs(&gate.tick(COLD_LIMIT_MS + 100)),
            ["window 9, 10: shown without the extension after 250 ms (limit 250 ms)"]
        );
        assert_eq!(
            logs(&gate.retarget(&[(7, None)], 400)),
            ["window 7: target cancelled (its screen is not connected)"]
        );
        let mut waiting = Gate::new(true, Some(CONTRACT));
        waiting.activate(0);
        let effects = waiting.tick(COLD_LIMIT_MS);
        assert_eq!(logs(&effects), ["extension: no greeting in 250 ms"]);
        assert!(matches!(effects[0], Log(Level::Warn, _)));
    }

    /// 20
    #[test]
    fn a_greeting_writes_the_state_file_when_it_has_another_value() {
        for file in [None, Some(2)] {
            let mut gate = Gate::new(true, file);
            assert_eq!(acts(gate.hello(0, 3, "50.6")), [File(Some(CONTRACT))]);
            assert_eq!(acts(gate.hello(1, 3, "50.6")), []);
        }
        let mut gate = Gate::new(true, Some(CONTRACT));
        assert_eq!(acts(gate.hello(0, 3, "50.6")), []);
    }

    /// 21: G3
    #[test]
    fn a_desktop_with_no_extension_forgets_the_screens_at_each_start() {
        let mut gate = Gate::new(false, None);
        assert_eq!(
            acts(gate.activate(0)),
            [FirstWindows {
                from_extension: false,
                forget: true
            }]
        );
        gate.first_windows_done();
        assert_eq!(acts(gate.activate(9)), [OpenWindow]);
    }
}
