//! Where a terminal window opens, which of its two saved places a change belongs to, and when
//! it goes back to its home place: the rules for a desktop that lets kukka place its windows
//! (GNOME on Wayland with kukka's GNOME Shell extension). Pure: the workspace keeps the
//! places and the connected screens, the frontend sets the size and the state, and the
//! extension applies the targets.
//!
//! A window has a home place, where it belongs, and a temporary place, where it was while its
//! home screen was not connected. The home place changes only while its screen is connected,
//! whoever moves the window, so a window comes back to its home after a dock was away. At
//! each list of screens each window whose home screen is connected gets its home place as a
//! target, so what the desktop changes at that moment never becomes the home place.
//!
//! The two geometry rules that need the work area, [`fit`] and [`centred`], run in the
//! extension. It has a JavaScript copy that its test checks against the table of cases of
//! this module (`window_placement/cases.json`).

use serde::{Deserialize, Serialize};

use crate::workspace::{WindowFrame, WindowState};

/// A connected screen as the GNOME Shell extension (or, without it, the toolkit) gives it,
/// and the copy of it in a saved place. The geometry is its place in the arrangement of the
/// screens, in logical pixels.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowScreen {
    /// The name of its port, such as `DP-6`. A dock can give the same monitor another one.
    pub connector: String,
    /// The vendor and the product from its EDID; empty when unknown.
    pub vendor: String,
    pub product: String,
    /// The serial from its EDID; empty when unknown (the toolkit never has it).
    pub serial: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

/// A place of a window: a screen, a frame and a state. The frame is the frame of the normal
/// state, which a maximized or full screen window gets back when it leaves that state. With a
/// screen, its position is from the top left corner of that screen, in logical pixels.
/// Without one, the desktop chooses the screen and the position: the frame gives only the
/// size (its position is in the units of the frontend, for macOS and Windows).
///
/// The workspace and the minimized state come only from the GNOME Shell extension (and the
/// minimized state from a toolkit that knows it); they are absent elsewhere.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    #[serde(default, skip_serializing_if = "is_normal")]
    pub state: WindowState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<WindowFrame>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<WindowScreen>,
    /// The index of its workspace. None for a window on all workspaces, and where the desktop
    /// gives no number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<u32>,
    /// The user put the window on all workspaces.
    #[serde(default, skip_serializing_if = "is_false")]
    pub all_workspaces: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub minimized: bool,
}

pub(crate) fn is_normal(state: &WindowState) -> bool {
    *state == WindowState::Normal
}

pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}

/// The place of a restored window in the order of the windows: a restore opens the windows
/// from order 0, and the window with `focus` had the focus last. The extension raises the
/// restored windows of a workspace from the smallest order and activates the `focus` window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stack {
    pub order: u32,
    pub focus: bool,
}

/// What the extension does with a window: put it at `place` (with the workspace and the
/// minimized state only for a window that opens) and, for a restored window that opens, put
/// it at its place in the order of the windows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowTarget {
    pub place: WindowPlace,
    pub stack: Option<Stack>,
}

/// A change of a window, as a frontend reports it ([`WindowPlaces::report`]).
#[derive(Clone, Debug, PartialEq)]
pub enum PlaceReport {
    /// From the GNOME Shell extension: the window is on the screen with `connector`, in
    /// `state`, and in the normal state at `frame` (from the top left corner of that screen).
    /// A window that GNOME tiled (the state `other` of the extension) is `Normal` with no
    /// frame. `placed`: the report confirms the window's target.
    /// `workspace`, `all_workspaces` and `minimized` as in [`WindowPlace`]; an extension older
    /// than these keys gives none and false.
    Shell {
        connector: String,
        state: WindowState,
        frame: Option<WindowFrame>,
        placed: bool,
        workspace: Option<u32>,
        all_workspaces: bool,
        minimized: bool,
    },
    /// From the toolkit: the size of the normal state.
    Size { width: f64, height: f64 },
    /// From the toolkit: the state.
    State(WindowState),
    /// From a toolkit that knows it (X11): the window is minimized or not.
    Minimized(bool),
    /// From a frontend that knows a window's Space / workspace without a screen (macOS):
    /// saved and applied only on relaunch (ADR 0028).
    Workspace(Option<u32>),
}

/// The two saved places of a terminal window and the target that it waits for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowPlaces {
    /// Where the window belongs. With a screen, it changes only while that screen is
    /// connected.
    pub home: WindowPlace,
    /// The latest place that the window had while its home screen was not connected.
    pub away: Option<WindowPlace>,
    target: Option<Target>,
    /// The place in the order of the restored windows, for the opening.
    stack: Option<Stack>,
}

/// A place that the extension has to give the window, until it confirms it.
#[derive(Clone, Debug, PartialEq)]
struct Target {
    place: WindowPlace,
    /// The place where the window opens ([`WindowPlaces::opening`]), not its home place.
    opening: bool,
}

impl WindowPlaces {
    /// The places that a window from the session file had: `home`, and `away` while its home
    /// screen was not connected.
    pub fn new(home: WindowPlace, away: Option<WindowPlace>) -> Self {
        Self {
            home,
            away,
            target: None,
            stack: None,
        }
    }

    /// A restore opens the window at this place in the order of the windows.
    pub fn set_stack(&mut self, stack: Stack) {
        self.stack = Some(stack);
    }

    /// The place in the order of the windows, while the window waits for its opening: the
    /// extension needs it only when the window shows.
    pub fn stack(&self) -> Option<Stack> {
        self.target
            .as_ref()
            .filter(|target| target.opening)
            .and(self.stack)
    }

    /// Where the window opens on `screens`. A place with a screen names the connected screen
    /// (its present connector), at the frame's position on it; a place without one opens on
    /// the screen with the pointer, centred with a cascade ([`centred`]), with the frame's
    /// size, or with the default size (`window.columns` x `window.rows`) when it has no frame.
    ///
    /// - The home screen is connected: the home place.
    /// - Not connected, and the temporary screen is: the temporary place.
    /// - Neither: the default size in the normal state, with no screen.
    /// - The home place has no screen (a new window, a file of an older kukka): the home
    ///   place, so the saved size and state.
    pub fn opening(&self, screens: &[WindowScreen]) -> WindowPlace {
        if self.home.screen.is_none() {
            return self.home.clone();
        }
        [Some(&self.home), self.away.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|place| on_connected_screen(place, screens))
            .unwrap_or_default()
    }

    /// The window opens and the extension places it: it waits for its opening (returned) as
    /// its target, until the extension confirms it, [`WindowPlaces::cancel_target`], or a
    /// list of screens gives the opening on those screens ([`WindowPlaces::go_home`]).
    pub fn wait_for_opening(&mut self, screens: &[WindowScreen]) -> WindowPlace {
        let place = self.opening(screens);
        self.target = Some(Target {
            place: place.clone(),
            opening: true,
        });
        place
    }

    /// The window no longer waits for a target: the extension will not get it, or kukka
    /// showed the window before the extension had it.
    pub fn cancel_target(&mut self) {
        self.target = None;
    }

    /// The target that the window waits for.
    pub fn target(&self) -> Option<&WindowPlace> {
        self.target.as_ref().map(|target| &target.place)
    }

    /// A new list of connected screens: the target of the window after it, returned. A window
    /// that opens gets its opening on these screens. Each other window gets its home place
    /// on its connected home screen, also when it is there already, and no target when its
    /// home screen is not connected (a target that waits is replaced or cancelled). That home
    /// place has no workspace and is not minimized: a window that shows keeps both.
    pub fn go_home(&mut self, screens: &[WindowScreen]) -> Option<&WindowPlace> {
        self.target = match &self.target {
            Some(target) if target.opening => Some(Target {
                place: self.opening(screens),
                opening: true,
            }),
            _ => on_connected_screen(&self.home, screens).map(|place| Target {
                place: WindowPlace {
                    workspace: None,
                    all_workspaces: false,
                    minimized: false,
                    ..place
                },
                opening: false,
            }),
        };
        self.target()
    }

    /// File a change of the window. A report of the toolkit changes only a home place without
    /// a screen: the size keeps the position. A report of the extension (with its workspace
    /// and minimized state, as the state), on the first rule that applies:
    ///
    /// 1. The window waits for a target and the report is not its confirmation: nothing.
    /// 2. A confirmation, and the home screen is connected: nothing. The result of kukka's
    ///    own target is not a move.
    /// 3. A confirmation, and the home screen is not connected: the temporary place.
    /// 4. The home place has no screen: the home place.
    /// 5. The home screen is connected: the home place, which then has the screen of the
    ///    report.
    /// 6. The home screen is not connected: the temporary place.
    ///
    /// A confirmation ends the target. A report on a screen that is not in `screens` changes
    /// no place.
    pub fn report(&mut self, report: &PlaceReport, screens: &[WindowScreen]) {
        let home = &mut self.home;
        let (connector, state, frame, placed, desk) = match report {
            PlaceReport::Size { width, height } if home.screen.is_none() => {
                let (x, y) = home.frame.map_or((0.0, 0.0), |frame| (frame.x, frame.y));
                home.frame = Some(WindowFrame {
                    x,
                    y,
                    width: *width,
                    height: *height,
                });
                return;
            }
            PlaceReport::State(state) if home.screen.is_none() => {
                home.state = *state;
                return;
            }
            PlaceReport::Minimized(minimized) if home.screen.is_none() => {
                home.minimized = *minimized;
                return;
            }
            PlaceReport::Workspace(workspace) if home.screen.is_none() => {
                home.workspace = *workspace;
                return;
            }
            PlaceReport::Size { .. }
            | PlaceReport::State(_)
            | PlaceReport::Minimized(_)
            | PlaceReport::Workspace(_) => {
                return;
            }
            PlaceReport::Shell {
                connector,
                state,
                frame,
                placed,
                workspace,
                all_workspaces,
                minimized,
            } => (
                connector,
                *state,
                *frame,
                *placed,
                (*workspace, *all_workspaces, *minimized),
            ),
        };
        if placed {
            self.target = None;
        } else if self.target.is_some() {
            return;
        }
        let Some(screen) = screens.iter().find(|s| s.connector == *connector) else {
            return;
        };
        let home_connected = home
            .screen
            .as_ref()
            .map(|saved| find_screen(saved, screens).is_some());
        let place = match home_connected {
            None | Some(true) => home,
            Some(false) => self.away.get_or_insert_default(),
        };
        // The confirmation of the home place keeps its frame, but the user can have moved
        // the window to another workspace or minimized it while the target was in work.
        if !(placed && home_connected == Some(true)) {
            place.screen = Some(screen.clone());
            place.state = state;
            if frame.is_some() {
                place.frame = frame;
            }
        }
        (place.workspace, place.all_workspaces, place.minimized) = desk;
    }

    /// The extension is gone for good: no place keeps a screen or a workspace. The home place
    /// keeps its size, state and minimized state and follows the toolkit again, the temporary
    /// place goes.
    pub fn forget_screens(&mut self) {
        self.home.screen = None;
        self.home.workspace = None;
        self.home.all_workspaces = false;
        self.away = None;
    }
}

/// The connected screen in `screens` that is `saved`, if any. With an EDID vendor or product
/// the candidates are the screens with the same vendor and product (the connector can
/// change), else the screens with the same connector and size. Of several equal monitors:
/// the one with the same serial (when both have one), else the one at the saved origin in
/// the arrangement, else the one on the saved connector, else the first.
pub fn find_screen<'a>(
    saved: &WindowScreen,
    screens: &'a [WindowScreen],
) -> Option<&'a WindowScreen> {
    let edid = !saved.vendor.is_empty() || !saved.product.is_empty();
    let candidates: Vec<&WindowScreen> = screens
        .iter()
        .filter(|s| {
            if edid {
                s.vendor == saved.vendor && s.product == saved.product
            } else {
                s.connector == saved.connector && s.width == saved.width && s.height == saved.height
            }
        })
        .collect();
    let first = |same: fn(&WindowScreen, &WindowScreen) -> bool| {
        candidates.iter().copied().find(|&s| same(s, saved))
    };
    first(|s, saved| !saved.serial.is_empty() && s.serial == saved.serial)
        .or_else(|| first(|s, saved| s.x == saved.x && s.y == saved.y))
        .or_else(|| first(|s, saved| s.connector == saved.connector))
        .or(candidates.first().copied())
}

/// `place` on its screen as it is connected now (with its present connector), if it is.
fn on_connected_screen(place: &WindowPlace, screens: &[WindowScreen]) -> Option<WindowPlace> {
    let screen = find_screen(place.screen.as_ref()?, screens)?;
    Some(WindowPlace {
        screen: Some(screen.clone()),
        ..place.clone()
    })
}

/// One step of the cascade of new windows, down and to the right, in logical pixels.
pub const CASCADE_STEP: f64 = 32.0;

/// `frame` fitted into the work area `work`: its width and height at most those of `work`,
/// then moved into `work` by the shortest way.
pub fn fit(frame: WindowFrame, work: WindowFrame) -> WindowFrame {
    let width = frame.width.min(work.width);
    let height = frame.height.min(work.height);
    WindowFrame {
        x: frame.x.min(work.x + work.width - width).max(work.x),
        y: frame.y.min(work.y + work.height - height).max(work.y),
        width,
        height,
    }
}

/// The frame of a window of `width` x `height` that has no saved position: its size fitted
/// into `work`, at the centre of `work`. While a corner in `taken` (the top left corners of
/// the other terminal windows on the screen) is less than half a step from the place in each
/// direction, the place moves one [`CASCADE_STEP`] down and to the right, as long as the
/// window stays in `work`. Offsets from `work` are rounded half away from zero.
pub fn centred(width: f64, height: f64, work: WindowFrame, taken: &[(f64, f64)]) -> WindowFrame {
    let (width, height) = (width.min(work.width), height.min(work.height));
    let mut x = work.x + ((work.width - width) / 2.0).round();
    let mut y = work.y + ((work.height - height) / 2.0).round();
    let near = |a: f64, b: f64| (a - b).abs() < CASCADE_STEP / 2.0;
    // Each taken corner blocks one place at most.
    for _ in taken {
        let is_taken = taken.iter().any(|&(tx, ty)| near(tx, x) && near(ty, y));
        let fits = x + CASCADE_STEP + width <= work.x + work.width
            && y + CASCADE_STEP + height <= work.y + work.height;
        if !is_taken || !fits {
            break;
        }
        x += CASCADE_STEP;
        y += CASCADE_STEP;
    }
    WindowFrame {
        x,
        y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Rect = [f64; 4];

    #[derive(serde::Deserialize)]
    struct FitCase {
        frame: Rect,
        work: Rect,
        result: Rect,
    }

    #[derive(serde::Deserialize)]
    struct CentredCase {
        size: [f64; 2],
        work: Rect,
        taken: Vec<[f64; 2]>,
        result: Rect,
    }

    #[derive(serde::Deserialize)]
    struct Cases {
        fit: Vec<FitCase>,
        centred: Vec<CentredCase>,
    }

    fn table() -> Cases {
        serde_json::from_str(include_str!("window_placement/cases.json")).unwrap()
    }

    fn rect([x, y, width, height]: Rect) -> WindowFrame {
        WindowFrame {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn fit_of_the_shared_table() {
        let cases = table().fit;
        assert!(cases.len() > 10);
        for case in cases {
            let got = fit(rect(case.frame), rect(case.work));
            assert_eq!(
                got,
                rect(case.result),
                "{:?} in {:?}",
                case.frame,
                case.work
            );
        }
    }

    #[test]
    fn centred_of_the_shared_table() {
        let cases = table().centred;
        assert!(cases.len() > 10);
        for case in cases {
            let taken: Vec<(f64, f64)> = case.taken.iter().map(|&[x, y]| (x, y)).collect();
            let [width, height] = case.size;
            let got = centred(width, height, rect(case.work), &taken);
            assert_eq!(
                got,
                rect(case.result),
                "{:?} in {:?} with {:?}",
                case.size,
                case.work,
                case.taken
            );
        }
    }

    fn screen(connector: &str, edid: [&str; 3], [x, y, width, height]: Rect) -> WindowScreen {
        let [vendor, product, serial] = edid.map(str::to_owned);
        WindowScreen {
            connector: connector.into(),
            vendor,
            product,
            serial,
            x,
            y,
            width,
            height,
            scale: 1.0,
        }
    }

    /// The screens of the machine of issue #35: a large one, a portrait one, the laptop.
    fn large() -> WindowScreen {
        WindowScreen {
            scale: 2.0,
            ..screen(
                "DP-6",
                ["AUS", "PA32QCV", "L1"],
                [1440.0, 496.0, 3008.0, 1692.0],
            )
        }
    }

    fn dell() -> WindowScreen {
        screen(
            "DP-7",
            ["DEL", "DELL U2722DE", "D1"],
            [0.0, 0.0, 1440.0, 2560.0],
        )
    }

    fn laptop() -> WindowScreen {
        WindowScreen {
            scale: 1.5,
            ..screen(
                "eDP-1",
                ["SDC", "0x41b3", ""],
                [4448.0, 788.0, 1920.0, 1200.0],
            )
        }
    }

    fn frame(x: f64, y: f64, width: f64, height: f64) -> WindowFrame {
        WindowFrame {
            x,
            y,
            width,
            height,
        }
    }

    fn place(screen: &WindowScreen, frame: WindowFrame, state: WindowState) -> WindowPlace {
        WindowPlace {
            state,
            frame: Some(frame),
            screen: Some(screen.clone()),
            ..WindowPlace::default()
        }
    }

    fn shell(screen: &WindowScreen, frame: WindowFrame, placed: bool) -> PlaceReport {
        PlaceReport::Shell {
            connector: screen.connector.clone(),
            state: WindowState::Normal,
            frame: Some(frame),
            placed,
            workspace: None,
            all_workspaces: false,
            minimized: false,
        }
    }

    fn found<'a>(saved: &WindowScreen, screens: &'a [WindowScreen]) -> Option<&'a str> {
        find_screen(saved, screens).map(|s| s.connector.as_str())
    }

    #[test]
    fn the_same_monitor_on_a_new_connector_is_found() {
        let saved = WindowScreen {
            connector: "DP-3".into(),
            ..large()
        };
        assert_eq!(found(&saved, &[dell(), large(), laptop()]), Some("DP-6"));
    }

    #[test]
    fn another_monitor_on_the_same_connector_is_not_connected() {
        let other = WindowScreen {
            vendor: "GSM".into(),
            product: "LG ULTRAFINE".into(),
            serial: "G1".into(),
            ..large()
        };
        assert_eq!(found(&large(), &[dell(), other, laptop()]), None);
        assert_eq!(found(&large(), &[]), None);
    }

    /// The virtual monitors of the GNOME harness: one vendor and product, three serials.
    fn virtual_monitor(n: u8, x: f64) -> WindowScreen {
        let serial = format!("0x0{n}");
        screen(
            &format!("Meta-{n}"),
            ["MetaVendor", "MetaVirtualMonitor", &serial],
            [x, 0.0, 1000.0, 600.0],
        )
    }

    #[test]
    fn of_two_equal_monitors_the_serial_decides() {
        let screens = [virtual_monitor(0, 0.0), virtual_monitor(1, 1000.0)];
        // Another connector and origin: the serial wins.
        let saved = WindowScreen {
            connector: "Meta-0".into(),
            x: 0.0,
            ..virtual_monitor(1, 1000.0)
        };
        assert_eq!(found(&saved, &screens), Some("Meta-1"));
    }

    #[test]
    fn of_two_equal_monitors_without_a_serial_the_origin_decides() {
        // The toolkit gives no serial.
        let gdk = |n, x| WindowScreen {
            serial: String::new(),
            ..virtual_monitor(n, x)
        };
        let screens = [gdk(0, 0.0), gdk(1, 1000.0)];
        let saved = WindowScreen {
            connector: "Meta-0".into(),
            ..virtual_monitor(1, 1000.0)
        };
        assert_eq!(found(&saved, &screens), Some("Meta-1"));
        // A serial on one side only does not count either.
        assert_eq!(found(&gdk(1, 1000.0), &screens), Some("Meta-1"));
    }

    #[test]
    fn of_two_equal_monitors_at_other_origins_the_connector_decides() {
        let screens = [virtual_monitor(0, 0.0), virtual_monitor(1, 1000.0)];
        let saved = WindowScreen {
            serial: String::new(),
            x: 500.0,
            ..virtual_monitor(1, 1000.0)
        };
        assert_eq!(found(&saved, &screens), Some("Meta-1"));
        // Nothing decides: the first.
        let nowhere = WindowScreen {
            connector: "Meta-9".into(),
            ..saved
        };
        assert_eq!(found(&nowhere, &screens), Some("Meta-0"));
    }

    #[test]
    fn a_monitor_without_an_edid_is_its_connector_and_size() {
        let bare =
            |connector: &str, width| screen(connector, ["", "", ""], [0.0, 0.0, width, 1080.0]);
        let screens = [bare("HDMI-1", 1920.0), bare("HDMI-2", 1920.0)];
        assert_eq!(found(&bare("HDMI-2", 1920.0), &screens), Some("HDMI-2"));
        assert_eq!(found(&bare("HDMI-2", 2560.0), &screens), None);
        assert_eq!(found(&bare("HDMI-3", 1920.0), &screens), None);
    }

    fn home_on_large() -> WindowPlaces {
        WindowPlaces::new(
            place(
                &large(),
                frame(565.0, 0.0, 2005.0, 1660.0),
                WindowState::Normal,
            ),
            None,
        )
    }

    #[test]
    fn o1_the_home_place_on_its_connected_screen() {
        let mut places = home_on_large();
        places.home.state = WindowState::Maximized;
        let moved = WindowScreen {
            connector: "DP-3".into(),
            ..large()
        };
        let opening = places.opening(&[laptop(), moved.clone()]);
        // The present connector.
        assert_eq!(
            opening,
            place(
                &moved,
                frame(565.0, 0.0, 2005.0, 1660.0),
                WindowState::Maximized
            )
        );
    }

    #[test]
    fn o2_the_temporary_place_while_the_home_screen_is_away() {
        let away = place(
            &laptop(),
            frame(100.0, 50.0, 1200.0, 800.0),
            WindowState::Normal,
        );
        let places = WindowPlaces::new(home_on_large().home, Some(away.clone()));
        assert_eq!(places.opening(&[laptop(), dell()]), away);
    }

    #[test]
    fn o3_the_default_place_when_neither_screen_is_connected() {
        let away = place(
            &laptop(),
            frame(100.0, 50.0, 1200.0, 800.0),
            WindowState::Maximized,
        );
        let mut places = WindowPlaces::new(home_on_large().home, Some(away));
        places.home.state = WindowState::Maximized;
        assert_eq!(places.opening(&[dell()]), WindowPlace::default());
        places.away = None;
        assert_eq!(places.opening(&[dell(), laptop()]), WindowPlace::default());
    }

    #[test]
    fn o4_a_home_place_without_a_screen_keeps_its_size_and_state() {
        let home = WindowPlace {
            state: WindowState::Fullscreen,
            frame: Some(frame(0.0, 0.0, 912.0, 582.0)),
            screen: None,
            ..WindowPlace::default()
        };
        let places = WindowPlaces::new(home.clone(), None);
        assert_eq!(places.opening(&[large()]), home);
    }

    #[test]
    fn o5_to_o8_a_window_with_no_saved_frame_gets_the_default_size() {
        // A restore with `default`: the state of the home place only.
        let kept_state = WindowPlace {
            state: WindowState::Maximized,
            ..WindowPlace::default()
        };
        let places = WindowPlaces::new(kept_state.clone(), None);
        assert_eq!(places.opening(&[large()]), kept_state);
        // A new window.
        assert_eq!(
            WindowPlaces::default().opening(&[large()]),
            WindowPlace::default()
        );
    }

    #[test]
    fn p1_a_report_while_a_target_waits_is_ignored() {
        let mut places = home_on_large();
        assert!(places.go_home(&[large()]).is_some());
        let before = places.clone();
        places.report(
            &shell(&large(), frame(0.0, 0.0, 1500.0, 846.0), false),
            &[large()],
        );
        assert_eq!(places, before);
    }

    #[test]
    fn p2_the_confirmation_on_the_home_screen_changes_nothing() {
        let mut places = home_on_large();
        places.go_home(&[large()]);
        // Fitted to a smaller work area: not the home frame.
        places.report(
            &shell(&large(), frame(0.0, 0.0, 1500.0, 846.0), true),
            &[large()],
        );
        assert_eq!(places, home_on_large());
        assert_eq!(places.target(), None);
    }

    #[test]
    fn p3_the_confirmation_away_from_home_is_the_temporary_place() {
        let mut places = home_on_large();
        let opening = places.wait_for_opening(&[laptop()]);
        assert_eq!(opening, WindowPlace::default());
        let report = shell(&laptop(), frame(300.0, 200.0, 1000.0, 650.0), true);
        places.report(&report, &[laptop()]);
        assert_eq!(places.home, home_on_large().home);
        assert_eq!(
            places.away,
            Some(place(
                &laptop(),
                frame(300.0, 200.0, 1000.0, 650.0),
                WindowState::Normal
            ))
        );
        assert_eq!(places.target(), None);
    }

    #[test]
    fn p4_a_home_place_without_a_screen_takes_the_report() {
        let mut places = WindowPlaces::default();
        places.wait_for_opening(&[large()]);
        places.report(
            &shell(&large(), frame(1004.0, 521.0, 1000.0, 650.0), true),
            &[large()],
        );
        assert_eq!(
            places.home,
            place(
                &large(),
                frame(1004.0, 521.0, 1000.0, 650.0),
                WindowState::Normal
            )
        );
        assert_eq!(places.away, None);
        // Also a report that is not a confirmation.
        let mut places = WindowPlaces::default();
        places.report(
            &shell(&dell(), frame(10.0, 20.0, 800.0, 600.0), false),
            &[dell()],
        );
        assert_eq!(
            places.home,
            place(
                &dell(),
                frame(10.0, 20.0, 800.0, 600.0),
                WindowState::Normal
            )
        );
    }

    #[test]
    fn p5_a_move_while_the_home_screen_is_connected_is_the_home_place() {
        let screens = [large(), dell()];
        let mut places = home_on_large();
        places.report(
            &shell(&large(), frame(10.0, 20.0, 1600.0, 900.0), false),
            &screens,
        );
        assert_eq!(
            places.home,
            place(
                &large(),
                frame(10.0, 20.0, 1600.0, 900.0),
                WindowState::Normal
            )
        );
        // To another screen: that is the home screen from then on.
        places.report(
            &shell(&dell(), frame(0.0, 30.0, 1400.0, 900.0), false),
            &screens,
        );
        assert_eq!(
            places.home,
            place(
                &dell(),
                frame(0.0, 30.0, 1400.0, 900.0),
                WindowState::Normal
            )
        );
        // A maximize keeps the frame of the normal state.
        let maximized = PlaceReport::Shell {
            connector: "DP-7".into(),
            state: WindowState::Maximized,
            frame: None,
            placed: false,
            workspace: None,
            all_workspaces: false,
            minimized: false,
        };
        places.report(&maximized, &screens);
        assert_eq!(
            places.home,
            place(
                &dell(),
                frame(0.0, 30.0, 1400.0, 900.0),
                WindowState::Maximized
            )
        );
        // Tiled by GNOME: the normal state with the last frame of the normal state.
        let tiled = PlaceReport::Shell {
            connector: "DP-6".into(),
            state: WindowState::Normal,
            frame: None,
            placed: false,
            workspace: None,
            all_workspaces: false,
            minimized: false,
        };
        places.report(&tiled, &screens);
        assert_eq!(
            places.home,
            place(
                &large(),
                frame(0.0, 30.0, 1400.0, 900.0),
                WindowState::Normal
            )
        );
        assert_eq!(places.away, None);
    }

    #[test]
    fn p6_a_move_while_the_home_screen_is_away_is_the_temporary_place() {
        let mut places = home_on_large();
        places.report(
            &shell(&laptop(), frame(5.0, 6.0, 1200.0, 800.0), false),
            &[laptop()],
        );
        places.report(
            &shell(&laptop(), frame(7.0, 8.0, 1200.0, 800.0), false),
            &[laptop()],
        );
        assert_eq!(places.home, home_on_large().home);
        assert_eq!(
            places.away,
            Some(place(
                &laptop(),
                frame(7.0, 8.0, 1200.0, 800.0),
                WindowState::Normal
            ))
        );
    }

    #[test]
    fn a_report_on_a_screen_that_is_not_connected_changes_no_place() {
        let mut places = home_on_large();
        places.go_home(&[large()]);
        places.report(
            &shell(&dell(), frame(5.0, 6.0, 1200.0, 800.0), true),
            &[large()],
        );
        assert_eq!(places, home_on_large(), "the confirmation ends the target");
    }

    #[test]
    fn a_report_of_the_toolkit_changes_no_place_with_a_screen() {
        let mut places = home_on_large();
        places.report(
            &PlaceReport::Size {
                width: 900.0,
                height: 600.0,
            },
            &[large()],
        );
        places.report(&PlaceReport::State(WindowState::Fullscreen), &[large()]);
        assert_eq!(places, home_on_large());
    }

    #[test]
    fn a_report_of_the_toolkit_follows_a_home_place_without_a_screen() {
        let mut places = WindowPlaces::new(
            WindowPlace {
                frame: Some(frame(40.0, 50.0, 912.0, 582.0)),
                ..WindowPlace::default()
            },
            None,
        );
        // Also while a target waits: the confirmation replaces it.
        places.wait_for_opening(&[large()]);
        places.report(
            &PlaceReport::Size {
                width: 1000.0,
                height: 600.0,
            },
            &[large()],
        );
        places.report(&PlaceReport::State(WindowState::Maximized), &[large()]);
        assert_eq!(
            places.home,
            WindowPlace {
                state: WindowState::Maximized,
                frame: Some(frame(40.0, 50.0, 1000.0, 600.0)),
                screen: None,
                ..WindowPlace::default()
            },
            "the size keeps the position"
        );
        let mut new = WindowPlaces::default();
        new.report(
            &PlaceReport::Size {
                width: 1000.0,
                height: 600.0,
            },
            &[],
        );
        assert_eq!(new.home.frame, Some(frame(0.0, 0.0, 1000.0, 600.0)));
    }

    #[test]
    fn t1_screens_that_come_one_after_the_other() {
        let mut places = home_on_large();
        // The dock is away: GNOME put the window on the laptop screen.
        assert_eq!(places.go_home(&[laptop()]), None);
        places.report(
            &shell(&laptop(), frame(1.0, 2.0, 1200.0, 800.0), false),
            &[laptop()],
        );
        // The portrait screen comes first: still no home.
        assert_eq!(places.go_home(&[laptop(), dell()]), None);
        // Then the large one: the window goes home.
        let screens = [laptop(), dell(), large()];
        assert_eq!(places.go_home(&screens), Some(&home_on_large().home));
        places.report(
            &shell(&large(), frame(565.0, 0.0, 2005.0, 1660.0), true),
            &screens,
        );
        assert_eq!(places.home, home_on_large().home);
        assert_eq!(
            places.away,
            Some(place(
                &laptop(),
                frame(1.0, 2.0, 1200.0, 800.0),
                WindowState::Normal
            )),
            "the temporary place stays"
        );
        // A move there is the home place again.
        places.report(
            &shell(&large(), frame(9.0, 9.0, 2005.0, 1660.0), false),
            &screens,
        );
        assert_eq!(places.home.frame, Some(frame(9.0, 9.0, 2005.0, 1660.0)));
    }

    #[test]
    fn t1_a_home_screen_that_comes_small_and_then_large_keeps_the_home_frame() {
        let mut places = home_on_large();
        let small = WindowScreen {
            width: 1504.0,
            height: 846.0,
            scale: 1.0,
            ..large()
        };
        let target = places
            .go_home(std::slice::from_ref(&small))
            .cloned()
            .unwrap();
        assert_eq!(target.frame, home_on_large().home.frame);
        assert_eq!(target.screen.as_ref(), Some(&small));
        // The extension fitted the frame to the small work area.
        places.report(
            &shell(&small, frame(0.0, 0.0, 1504.0, 846.0), true),
            &[small],
        );
        assert_eq!(places, home_on_large());
        // The final mode: the home frame again. GNOME's late size for the change comes
        // while that target waits.
        assert_eq!(places.go_home(&[large()]), Some(&home_on_large().home));
        places.report(
            &shell(&large(), frame(0.0, 0.0, 1504.0, 846.0), false),
            &[large()],
        );
        assert_eq!(places.home, home_on_large().home);
        places.report(
            &shell(&large(), frame(565.0, 0.0, 2005.0, 1660.0), true),
            &[large()],
        );
        assert_eq!(places, home_on_large());
    }

    #[test]
    fn t1_an_equal_list_gives_the_target_again() {
        let mut places = home_on_large();
        let screens = [large(), dell()];
        places.go_home(&screens);
        places.report(
            &shell(&large(), frame(565.0, 0.0, 2005.0, 1660.0), true),
            &screens,
        );
        assert_eq!(places.target(), None);
        assert_eq!(places.go_home(&screens), Some(&home_on_large().home));
    }

    #[test]
    fn t1_a_new_list_replaces_or_cancels_the_target() {
        let mut places = home_on_large();
        places.go_home(&[large()]);
        // The dock gave the monitor a new connector: the target names it.
        let moved = WindowScreen {
            connector: "DP-3".into(),
            ..large()
        };
        let target = places.go_home(std::slice::from_ref(&moved)).cloned();
        assert_eq!(target.and_then(|t| t.screen), Some(moved));
        // The home screen went away before the confirmation: no target, so GNOME's move is
        // the temporary place.
        assert_eq!(places.go_home(&[laptop()]), None);
        places.report(
            &shell(&laptop(), frame(5.0, 6.0, 1200.0, 800.0), false),
            &[laptop()],
        );
        assert_eq!(
            places.away,
            Some(place(
                &laptop(),
                frame(5.0, 6.0, 1200.0, 800.0),
                WindowState::Normal
            ))
        );
        assert_eq!(places.home, home_on_large().home);
    }

    #[test]
    fn t1_a_window_that_opens_gets_its_opening_on_the_new_screens() {
        let mut places = home_on_large();
        assert_eq!(places.wait_for_opening(&[laptop()]), WindowPlace::default());
        // The home screen connects before the extension placed the window.
        assert_eq!(
            places.go_home(&[laptop(), large()]),
            Some(&home_on_large().home)
        );
        // It goes away again: the window still opens, now at the default place.
        assert_eq!(places.go_home(&[laptop()]), Some(&WindowPlace::default()));
        // A new window waits for its opening across lists.
        let mut new = WindowPlaces::default();
        new.wait_for_opening(&[laptop()]);
        assert_eq!(
            new.go_home(&[laptop(), dell()]),
            Some(&WindowPlace::default())
        );
        new.cancel_target();
        assert_eq!(new.go_home(&[laptop(), dell()]), None);
    }

    #[test]
    fn forgotten_screens_leave_the_size_and_the_state() {
        let away = place(
            &laptop(),
            frame(100.0, 50.0, 1200.0, 800.0),
            WindowState::Normal,
        );
        let mut places = WindowPlaces::new(home_on_large().home, Some(away));
        places.home.state = WindowState::Maximized;
        places.forget_screens();
        let home = WindowPlace {
            state: WindowState::Maximized,
            frame: Some(frame(565.0, 0.0, 2005.0, 1660.0)),
            screen: None,
            ..WindowPlace::default()
        };
        assert_eq!(places, WindowPlaces::new(home.clone(), None));
        // The window then opens as O4, and the toolkit's size counts again.
        assert_eq!(places.opening(&[large()]), home);
        places.report(
            &PlaceReport::Size {
                width: 800.0,
                height: 500.0,
            },
            &[large()],
        );
        assert_eq!(places.home.frame, Some(frame(565.0, 0.0, 800.0, 500.0)));
    }

    /// A report of the extension with the new keys.
    fn on_workspace(
        screen: &WindowScreen,
        workspace: Option<u32>,
        all_workspaces: bool,
        minimized: bool,
    ) -> PlaceReport {
        PlaceReport::Shell {
            connector: screen.connector.clone(),
            state: WindowState::Normal,
            frame: Some(frame(565.0, 0.0, 2005.0, 1660.0)),
            placed: false,
            workspace,
            all_workspaces,
            minimized,
        }
    }

    #[test]
    fn a_report_of_the_extension_gives_the_workspace_and_the_minimized_state() {
        let mut places = home_on_large();
        places.report(&on_workspace(&large(), Some(2), false, true), &[large()]);
        assert_eq!(places.home.workspace, Some(2));
        assert!(places.home.minimized);
        assert!(!places.home.all_workspaces);
        // The opening has them.
        let opening = places.opening(&[large()]);
        assert_eq!((opening.workspace, opening.minimized), (Some(2), true));
        // A window on all workspaces has no number. An extension older than the keys
        // gives none.
        let all = on_workspace(&large(), None, true, false);
        places.report(&all, &[large()]);
        assert_eq!(places.home.workspace, None);
        assert!(places.home.all_workspaces);
        assert!(!places.home.minimized);
    }

    /// GNOME 46 sends the screens again when a workspace comes: the windows go home, and
    /// the extension confirms with the workspace and the minimized state that the user gave
    /// them while kukka ignored the reports.
    #[test]
    fn a_confirmation_at_home_gives_the_workspace_and_the_minimized_state() {
        let mut places = home_on_large();
        places.go_home(&[large()]);
        let home = places.home.clone();
        let confirmation = match on_workspace(&large(), Some(1), false, true) {
            PlaceReport::Shell {
                connector,
                workspace,
                all_workspaces,
                minimized,
                ..
            } => PlaceReport::Shell {
                connector,
                state: home.state,
                frame: home.frame,
                placed: true,
                workspace,
                all_workspaces,
                minimized,
            },
            other => other,
        };
        places.report(&confirmation, &[large()]);
        assert_eq!(places.target(), None);
        assert_eq!(
            (places.home.workspace, places.home.minimized),
            (Some(1), true)
        );
        assert_eq!(places.home.frame, home.frame);
    }

    #[test]
    fn the_temporary_place_gets_the_workspace_too() {
        let mut places = home_on_large();
        places.report(&on_workspace(&laptop(), Some(1), false, false), &[laptop()]);
        assert_eq!(places.away.as_ref().unwrap().workspace, Some(1));
        assert_eq!(places.home.workspace, None);
    }

    #[test]
    fn only_the_opening_target_has_the_workspace_and_the_stack() {
        let mut places = home_on_large();
        places.report(&on_workspace(&large(), Some(2), false, true), &[large()]);
        places.set_stack(Stack {
            order: 1,
            focus: true,
        });
        assert_eq!(places.stack(), None);
        let opening = places.wait_for_opening(&[large()]);
        assert_eq!(opening.workspace, Some(2));
        assert!(opening.minimized);
        assert_eq!(
            places.stack(),
            Some(Stack {
                order: 1,
                focus: true
            })
        );
        // A list of screens while it opens: still the opening.
        let again = places.go_home(&[large(), laptop()]).cloned().unwrap();
        assert_eq!(again.workspace, Some(2));
        assert!(places.stack().is_some());
        // A window that shows goes home at a list of screens, and keeps its workspace and
        // its minimized state.
        places.cancel_target();
        let home = places.go_home(&[large()]).cloned().unwrap();
        assert_eq!(home.workspace, None);
        assert!(!home.minimized && !home.all_workspaces);
        assert_eq!(home.frame, places.home.frame);
        assert_eq!(places.stack(), None);
        assert_eq!(places.home.workspace, Some(2));
    }

    #[test]
    fn the_toolkit_gives_the_minimized_state_of_a_home_place_without_a_screen() {
        let mut places = WindowPlaces::default();
        places.report(&PlaceReport::Minimized(true), &[]);
        assert!(places.home.minimized);
        places.report(&PlaceReport::Workspace(Some(238)), &[]);
        assert_eq!(places.home.workspace, Some(238));
        places.report(&PlaceReport::Workspace(None), &[]);
        assert_eq!(places.home.workspace, None);
        let mut placed = home_on_large();
        placed.report(&PlaceReport::Minimized(true), &[large()]);
        placed.report(&PlaceReport::Workspace(Some(238)), &[large()]);
        assert!(!placed.home.minimized);
        assert_eq!(placed.home.workspace, None);
    }

    #[test]
    fn forgotten_screens_forget_the_workspace_and_keep_the_minimized_state() {
        let mut places = home_on_large();
        places.report(&on_workspace(&large(), Some(2), false, true), &[large()]);
        places.home.all_workspaces = true;
        places.forget_screens();
        assert_eq!(places.home.workspace, None);
        assert!(!places.home.all_workspaces);
        assert!(places.home.minimized);
    }

    #[test]
    fn a_place_without_the_new_keys_reads_and_writes_as_before() {
        let place: WindowPlace = toml::from_str("state = \"maximized\"").unwrap();
        assert_eq!(
            place,
            WindowPlace {
                state: WindowState::Maximized,
                ..WindowPlace::default()
            }
        );
        assert_eq!(toml::to_string(&place).unwrap(), "state = \"maximized\"\n");
        let with = WindowPlace {
            workspace: Some(0),
            all_workspaces: true,
            minimized: true,
            ..WindowPlace::default()
        };
        let text = toml::to_string(&with).unwrap();
        assert_eq!(
            text,
            "workspace = 0\nall_workspaces = true\nminimized = true\n"
        );
        assert_eq!(toml::from_str::<WindowPlace>(&text).unwrap(), with);
    }
}
