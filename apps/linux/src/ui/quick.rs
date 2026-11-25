//! The quick terminal (hotkey window): how each `[hotkey]` option works on this desktop.
//!
//! - wlr-layer-shell (KDE Plasma, Sway, Hyprland): a layer surface anchored to `position`.
//! - X11: kukka sizes the window for the work area of the chosen screen and moves it there
//!   with Xlib after each map (GTK 4 has no move call).
//! - GNOME on Wayland and other Wayland desktops without layer-shell: the compositor places
//!   every new window itself (Mutter: on the screen with the pointer), so kukka sets only
//!   the size for `position`, or full screen.
//!
//! On the first two it slides in and out from its edge over `animation_ms` ([`Slide`]); with
//! 0 it shows and hides at once. On GNOME the GNOME Shell extension (`gnome_extension`)
//! places the window, and with 0 it turns GNOME's own animation off for it.
//! [`Desktop::note`] gives the preferences one sentence for each option that has no effect
//! here. The window has no title bar on each desktop: it is a panel, not a document window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, LayerShell};
use kukka_core::config::{HotkeyConfig, HotkeyPosition, HotkeyScreen};
use kukka_core::hotkey_frame::{Frame, hotkey_frame};

use super::app::with_ws;
use super::window::KukkaWindow;
use super::{gnome_extension, gnome_keys};

/// What the desktop lets kukka do with the quick terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    /// A Wayland compositor with wlr-layer-shell.
    LayerShell,
    /// An X11 session (also GNOME on Xorg).
    X11,
    /// GNOME on Wayland: Mutter has no layer-shell and places windows itself.
    Gnome,
    /// Another Wayland compositor without layer-shell (Weston...).
    OtherWayland,
}

impl Desktop {
    /// The desktop of the default display.
    pub fn current() -> Self {
        thread_local! {
            static CURRENT: Desktop = Desktop::detect();
        }
        CURRENT.with(|desktop| *desktop)
    }

    fn detect() -> Self {
        let x11 = gdk::Display::default().is_some_and(|d| d.backend().is_x11());
        // gtk4-layer-shell asserts on a display that is not Wayland.
        let layer_shell = !x11 && gtk4_layer_shell::is_supported();
        let gnome = gnome_keys::is_gnome(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref());
        Self::of(x11, layer_shell, gnome)
    }

    fn of(x11: bool, layer_shell: bool, gnome: bool) -> Self {
        match (x11, layer_shell, gnome) {
            (true, ..) => Self::X11,
            (false, true, _) => Self::LayerShell,
            (false, false, true) => Self::Gnome,
            (false, false, false) => Self::OtherWayland,
        }
    }

    /// Whether kukka's GNOME Shell extension places the hotkey window here: GNOME on
    /// Wayland only. On every other desktop kukka places it itself (layer-shell, Xlib) or
    /// cannot, and nothing of the extension runs (`gnome_extension`).
    pub fn uses_extension(self) -> bool {
        self == Desktop::Gnome
    }

    /// The sentence that the preferences row of `[hotkey]` option `key` adds on this
    /// desktop: why the option has no effect here, and what happens instead. `None`: the
    /// option works, also where the active GNOME Shell extension (`extension`) places the
    /// window. Short, so that the value of a drop-down row stays in view beside it.
    pub fn note(self, key: &str, extension: bool) -> Option<&'static str> {
        use Desktop::*;
        // The extension places the window. It does not slide it: GNOME animates it, and
        // with Off (0) the extension turns GNOME's animation off for it.
        if extension && self.uses_extension() {
            return (key == "animation_ms").then_some("GNOME animates it unless it is Off.");
        }
        Some(match (self, key) {
            (Gnome, "position") => "GNOME chooses the place; this sets the shape.",
            (OtherWayland, "position") => "The desktop picks the place; this sets the shape.",
            (Gnome, "screen") => "No effect: GNOME uses the pointer's screen.",
            (OtherWayland, "screen") => "No effect: the desktop chooses the screen.",
            (LayerShell, "screen") => "The desktop chooses for Pointer and Focused.",
            (Gnome, "animation_ms") => "No effect: GNOME has its own animation.",
            (OtherWayland, "animation_ms") => "No effect: the desktop has its own animation.",
            (Gnome, "all_workspaces") => "No effect: GNOME opens it on the workspace in use.",
            (OtherWayland, "all_workspaces") => "No effect: it opens on the workspace in use.",
            (LayerShell, "all_workspaces") => "No effect: it shows on every workspace here.",
            _ => return None,
        })
    }
}

/// Adapts the preferences row of `[hotkey]` option `key` (`hotkey.position`...) to this
/// desktop: "Off" for an animation of 0, and the note under `help`, kept current while the
/// GNOME Shell extension comes and goes.
pub fn adapt_row(row: &adw::ActionRow, key: &str, help: &str) {
    let desktop = Desktop::current();
    let Some(key) = key.strip_prefix("hotkey.") else {
        return;
    };
    if key == "animation_ms"
        && let Some(row) = row.downcast_ref::<adw::SpinRow>()
    {
        show_off(row);
    }
    if desktop.note(key, false).is_none() {
        return;
    }
    let (key, help) = (key.to_owned(), help.to_owned());
    let set = move |row: &adw::ActionRow| {
        row.set_subtitle(
            &match desktop.note(&key, gnome_extension::active().is_some()) {
                Some(note) => format!("{help}\n{note}"),
                None => help.clone(),
            },
        );
    };
    set(row);
    if desktop.uses_extension() {
        let row = row.downgrade();
        gnome_extension::connect_changed(move || {
            if let Some(row) = row.upgrade() {
                set(&row);
            }
        });
    }
}

/// The Animation row shows 0 as "Off": the window shows and hides at once. It takes "Off"
/// back as 0.
fn show_off(row: &adw::SpinRow) {
    // A spin row made with a range takes only digits; the text goes to its spin button.
    fn output(row: &adw::SpinRow) -> bool {
        let field = row.delegate().filter(|_| row.value() == 0.0);
        if let Some(field) = &field {
            field.set_text("Off");
        }
        field.is_some()
    }
    row.set_numeric(false);
    row.connect_output(output);
    row.connect_input(|row| {
        row.text()
            .trim()
            .eq_ignore_ascii_case("off")
            .then_some(Ok(0.0))
    });
    output(row);
}

/// Whether kukka slides the quick terminal: `none` (it shows and hides at once), `ready`
/// (the next show and hide slide) or `running` (a slide is in progress). For scripted
/// checks (`ui/debug.rs`).
pub fn slide_state() -> &'static str {
    if RUNNING.with_borrow(Option::is_some) {
        "running"
    } else if SLIDE.get().is_some() {
        "ready"
    } else {
        "none"
    }
}

/// A rectangle in logical pixels (GDK application pixels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl From<gdk::Rectangle> for Rect {
    fn from(r: gdk::Rectangle) -> Self {
        Self {
            x: r.x(),
            y: r.y(),
            width: r.width(),
            height: r.height(),
        }
    }
}

/// Where the quick terminal goes for `position` and `percent`: `work` is the part of the
/// screen without panels and docks, `screen` the whole screen. The rule of the core
/// ([`hotkey_frame`]), which the other frontends and the GNOME Shell extension use too.
pub fn frame(position: HotkeyPosition, percent: u8, work: Rect, screen: Rect) -> Rect {
    let to_frame = |r: Rect| {
        Frame::new(
            f64::from(r.x),
            f64::from(r.y),
            f64::from(r.width),
            f64::from(r.height),
        )
    };
    let f = hotkey_frame(position, percent, to_frame(work), to_frame(screen));
    // The core rounds: the values are whole pixels.
    Rect {
        x: f.x as i32,
        y: f.y as i32,
        width: f.width as i32,
        height: f.height as i32,
    }
}

/// Where a slide in from the edge of `position` starts: `frame` moved off its edge. `None`
/// for the positions without an edge.
pub fn slide_start(position: HotkeyPosition, frame: Rect) -> Option<Rect> {
    let (dx, dy) = match position {
        HotkeyPosition::Top => (0, -frame.height),
        HotkeyPosition::Bottom => (0, frame.height),
        HotkeyPosition::Left => (-frame.width, 0),
        HotkeyPosition::Right => (frame.width, 0),
        HotkeyPosition::Center | HotkeyPosition::Fullscreen => return None,
    };
    Some(Rect {
        x: frame.x + dx,
        y: frame.y + dy,
        ..frame
    })
}

/// Whether two rectangles share pixels.
fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// Whether a slide that starts at `start` (see [`slide_start`]) stays off the screens other
/// than `monitor`. The window starts just outside its own screen, so another screen at that
/// edge would show it there (X11 moves the window, and Sway draws the part of a layer
/// surface outside its output on the output next to it).
fn slide_stays_on(monitor: &gdk::Monitor, start: Rect) -> bool {
    let monitors = monitor.display().monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
        .filter(|other| other != monitor)
        .all(|other| !overlap(start, Rect::from(other.geometry())))
}

/// How the quick terminal slides in from its edge: on X11 kukka moves the window from `from`
/// to `to`; with layer-shell it moves the margin of the anchored `edge` from about `-extent`
/// to 0.
#[derive(Clone, Copy)]
enum Slide {
    Move { from: Rect, to: Rect },
    Margin { edge: Edge, extent: i32 },
}

impl Slide {
    /// Puts the window at `t` of the way in: 0 is out of view, 1 is in place.
    fn step(self, win: &KukkaWindow, t: f64) {
        let lerp = |a: i32, b: i32| a + (f64::from(b - a) * t).round() as i32;
        match self {
            Slide::Move { from, to } => x11::move_to(
                win,
                Rect {
                    x: lerp(from.x, to.x),
                    y: lerp(from.y, to.y),
                    ..to
                },
            ),
            // One row of pixels stays in view: a compositor sends no frame callbacks to a
            // surface out of view, and GTK's frame clock, thus the slide, would stop.
            Slide::Margin { edge, extent } => win.set_margin(edge, lerp(1 - extent, 0)),
        }
    }
}

thread_local! {
    /// Where the X11 quick terminal goes when it maps.
    static TARGET: Cell<Option<Rect>> = const { Cell::new(None) };
    /// The slide of the next show and hide (`animation_ms` > 0 and an edge position).
    static SLIDE: Cell<Option<Slide>> = const { Cell::new(None) };
    /// The animation in progress, which a new show or hide replaces.
    static RUNNING: RefCell<Option<gtk::TickCallbackId>> = const { RefCell::new(None) };
    /// On Wayland: the window entered a screen since it mapped.
    static PLACED_ON: Cell<bool> = const { Cell::new(false) };
    /// The `[hotkey]` config that the window has.
    static APPLIED: RefCell<Option<HotkeyConfig>> = const { RefCell::new(None) };
}

/// Makes `win` the quick terminal: no title bar, the desktop's way to place it, and hiding
/// when it loses the focus. Then [`prepare`] sizes it for its first show.
pub fn setup(win: &KukkaWindow) {
    use gtk4_layer_shell::{KeyboardMode, Layer};

    win.add_css_class("quick-terminal");
    win.set_hide_on_close(true);
    win.set_decorated(false);
    if let Some(header) = find_header_bar(win.upcast_ref()) {
        header.set_visible(false);
    }
    let desktop = Desktop::current();
    glib::g_info!("kukka", "quick terminal: {:?}", desktop);
    match desktop {
        Desktop::LayerShell => {
            win.init_layer_shell();
            win.set_namespace(Some("kukka-quick-terminal"));
            win.set_layer(Layer::Top);
            win.set_keyboard_mode(KeyboardMode::OnDemand);
            win.connect_map(slide_in);
        }
        Desktop::X11 => {
            WidgetExt::realize(win);
            if let Some(surface) = x11_surface(win) {
                surface.set_skip_taskbar_hint(true);
                surface.set_skip_pager_hint(true);
            }
            win.connect_map(|win| {
                x11::set_all_workspaces(win, hotkey().all_workspaces);
                match (SLIDE.get(), TARGET.get()) {
                    (Some(_), _) => slide_in(win),
                    (None, Some(frame)) => x11::move_to(win, frame),
                    (None, None) => {}
                }
            });
        }
        Desktop::Gnome | Desktop::OtherWayland => {}
    }
    if desktop != Desktop::X11 {
        // The compositor chooses the screen: size the window for the first one it enters
        // after a map. Later it can also enter another screen while it grows over two.
        win.connect_map(|_| PLACED_ON.set(false));
        win.connect_realize(|win| {
            if let Some(surface) = win.surface() {
                let win = win.downgrade();
                surface.connect_enter_monitor(move |_, monitor| {
                    if let Some(win) = win.upgrade()
                        && !PLACED_ON.replace(true)
                    {
                        apply_soon(&win, Some(monitor.clone()));
                    }
                });
            }
        });
    }
    win.connect_is_active_notify(|win| {
        if !win.is_active() && win.is_visible() && hotkey().hide_on_focus_loss {
            hide(win);
        }
    });
    // Leaving full screen gives the window its size from before: apply the config after.
    win.connect_fullscreened_notify(|win| {
        if !win.is_fullscreen() && win.is_visible() {
            let monitor = current_monitor(win);
            apply_soon(win, monitor);
        }
    });
    prepare(win);
    gnome_extension::placement_changed();
}

/// Shows the quick terminal on the screen of `[hotkey] screen`.
pub fn present(win: &KukkaWindow) {
    if !win.is_visible() {
        prepare(win);
    }
    win.present();
}

/// Hides the quick terminal; it slides out first where it slides in.
pub fn hide(win: &KukkaWindow) {
    match SLIDE.get() {
        Some(slide) => animate(win, slide, true, |win| win.set_visible(false)),
        None => win.set_visible(false),
    }
}

/// The window mapped: it slides in from its edge, if it has a slide.
fn slide_in(win: &KukkaWindow) {
    if let Some(slide) = SLIDE.get() {
        slide.step(win, 0.0);
        animate(win, slide, false, |_| {});
    }
}

/// The config changed: when `[hotkey]` changed, a quick terminal on screen takes the new
/// place and size at once; a hidden one takes them when it shows.
pub fn config_changed(win: &KukkaWindow) {
    gnome_extension::placement_changed();
    let config = hotkey();
    if win.is_visible() && APPLIED.with_borrow(|applied| applied.as_ref() != Some(&config)) {
        apply(win, &config, current_monitor(win));
    }
}

/// Applies the config on `monitor` after the frame of the compositor's change in progress (a
/// new screen, the end of full screen): GTK lays out that frame in the compositor's size and
/// keeps it as the default size, which would undo a size set before.
fn apply_soon(win: &KukkaWindow, monitor: Option<gdk::Monitor>) {
    let Some(clock) = win.frame_clock() else {
        return;
    };
    let handler = Rc::new(Cell::new(None));
    let id = clock.connect_after_paint(glib::clone!(
        #[weak]
        win,
        #[strong]
        handler,
        move |clock| {
            if let Some(id) = handler.take() {
                clock.disconnect(id);
            }
            apply(&win, &hotkey(), monitor.clone());
        }
    ));
    handler.set(Some(id));
    clock.request_phase(gdk::FrameClockPhase::AFTER_PAINT);
}

fn current_monitor(win: &KukkaWindow) -> Option<gdk::Monitor> {
    let surface = win.surface()?;
    WidgetExt::display(win).monitor_at_surface(&surface)
}

fn hotkey() -> HotkeyConfig {
    with_ws(|ws| ws.config().hotkey.clone())
}

/// Before a show: the config on the screen of `[hotkey] screen`.
fn prepare(win: &KukkaWindow) {
    let config = hotkey();
    let monitor = chosen_monitor(&config);
    apply(win, &config, monitor);
}

/// Applies `config` to `win` on `monitor` (`None`: the first one).
fn apply(win: &KukkaWindow, config: &HotkeyConfig, monitor: Option<gdk::Monitor>) {
    let Some(monitor) = monitor.or_else(first_monitor) else {
        return;
    };
    APPLIED.set(Some(config.clone()));
    let screen = Rect::from(monitor.geometry());
    match Desktop::current() {
        Desktop::LayerShell => layer_shell(win, config, &monitor),
        Desktop::X11 => {
            let work = monitor
                .downcast_ref::<gdk4_x11::X11Monitor>()
                .map_or(screen, |m| m.workarea().into());
            let frame = frame(config.position, config.size, work, screen);
            if config.position == HotkeyPosition::Fullscreen {
                TARGET.set(None);
                SLIDE.set(None);
                win.fullscreen_on_monitor(&monitor);
                return;
            }
            win.unfullscreen();
            TARGET.set(Some(frame));
            SLIDE.set(
                slide_start(config.position, frame)
                    .filter(|_| config.animation_ms > 0)
                    .filter(|&from| slide_stays_on(&monitor, from))
                    .map(|from| Slide::Move { from, to: frame }),
            );
            win.set_default_size(frame.width, frame.height);
            if win.is_mapped() {
                x11::move_to(win, frame);
                x11::set_all_workspaces(win, config.all_workspaces);
            }
        }
        // The compositor places the window and keeps it in the work area: ask for the
        // share of the whole screen. The GNOME Shell extension sets the frame of a window
        // on screen; this size is only the first one, as Mutter takes the extension's
        // frame after the window's first frame.
        Desktop::Gnome | Desktop::OtherWayland => {
            if config.position == HotkeyPosition::Fullscreen {
                win.fullscreen();
                return;
            }
            win.unfullscreen();
            if gnome_extension::active().is_none() || !win.is_mapped() {
                let frame = frame(config.position, config.size, screen, screen);
                win.set_default_size(frame.width, frame.height);
            }
        }
    }
}

fn layer_shell(win: &KukkaWindow, config: &HotkeyConfig, monitor: &gdk::Monitor) {
    let anchors: &[Edge] = match config.position {
        HotkeyPosition::Top => &[Edge::Top, Edge::Left, Edge::Right],
        HotkeyPosition::Bottom => &[Edge::Bottom, Edge::Left, Edge::Right],
        HotkeyPosition::Left => &[Edge::Left, Edge::Top, Edge::Bottom],
        HotkeyPosition::Right => &[Edge::Right, Edge::Top, Edge::Bottom],
        HotkeyPosition::Center => &[],
        HotkeyPosition::Fullscreen => &[Edge::Top, Edge::Bottom, Edge::Left, Edge::Right],
    };
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        win.set_anchor(edge, anchors.contains(&edge));
        win.set_margin(edge, 0);
    }
    // `pointer` and `focused` leave the choice to the compositor (its focused output).
    win.set_monitor(match config.screen {
        HotkeyScreen::Primary => Some(monitor),
        HotkeyScreen::Pointer | HotkeyScreen::Focused => None,
    });
    let screen = Rect::from(monitor.geometry());
    let frame = frame(config.position, config.size, screen, screen);
    win.set_default_size(frame.width, frame.height);
    // The first anchor is the edge it slides in from.
    let slide = match config.position {
        HotkeyPosition::Top | HotkeyPosition::Bottom => Some(frame.height),
        HotkeyPosition::Left | HotkeyPosition::Right => Some(frame.width),
        HotkeyPosition::Center | HotkeyPosition::Fullscreen => None,
    };
    SLIDE.set(
        slide
            .filter(|_| config.animation_ms > 0)
            .filter(|_| {
                slide_start(config.position, frame).is_none_or(|from| slide_stays_on(monitor, from))
            })
            .map(|extent| Slide::Margin {
                edge: anchors[0],
                extent,
            }),
    );
}

/// The monitor for `[hotkey] screen`. On X11 kukka asks the X server; on Wayland a client
/// cannot know the pointer or the focused window of another app, so it is the monitor of
/// the active kukka window, else the first one (the compositor chooses, see
/// [`Desktop::note`]).
fn chosen_monitor(config: &HotkeyConfig) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    if Desktop::current() == Desktop::X11 {
        return x11::monitor(&display, config.screen);
    }
    if config.screen == HotkeyScreen::Primary {
        return first_monitor();
    }
    let app = super::app::KukkaApplication::get()?;
    let active = app.active_window()?.surface()?;
    display.monitor_at_surface(&active)
}

fn first_monitor() -> Option<gdk::Monitor> {
    gdk::Display::default()?
        .monitors()
        .item(0)
        .and_downcast::<gdk::Monitor>()
}

fn x11_surface(win: &KukkaWindow) -> Option<gdk4_x11::X11Surface> {
    win.surface().and_downcast::<gdk4_x11::X11Surface>()
}

/// The header bar of the window's content (`KukkaWindow::build_ui` has one).
fn find_header_bar(root: &gtk::Widget) -> Option<adw::HeaderBar> {
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(header) = widget.downcast_ref::<adw::HeaderBar>() {
            return Some(header.clone());
        }
        if let Some(header) = find_header_bar(&widget) {
            return Some(header);
        }
        child = widget.next_sibling();
    }
    None
}

/// Slides `win` in (or `out`) over `animation_ms`, then runs `done`.
fn animate(win: &KukkaWindow, slide: Slide, out: bool, done: impl Fn(&KukkaWindow) + 'static) {
    if let Some(running) = RUNNING.take() {
        running.remove();
    }
    let ms = f64::from(hotkey().animation_ms.max(1));
    let start = Cell::new(None);
    let id = win.add_tick_callback(move |win, clock| {
        let now = clock.frame_time();
        let begin = start.get().unwrap_or(now);
        start.set(Some(begin));
        let t = ((now - begin) as f64 / (ms * 1000.0)).min(1.0);
        // Ease out: fast at first, slow at the end.
        let eased = 1.0 - (1.0 - t).powi(3);
        slide.step(win, if out { 1.0 - eased } else { eased });
        if t < 1.0 {
            return glib::ControlFlow::Continue;
        }
        RUNNING.take();
        done(win);
        glib::ControlFlow::Break
    });
    RUNNING.replace(Some(id));
}

/// The X11 parts: GTK 4 cannot move a window, ask for the pointer or read the active
/// window, so these go to the X server through Xlib (`x11-dl`, which `ashpd` also uses).
mod x11 {
    use std::ffi::{c_int, c_uchar, c_uint, c_ulong};

    use gdk4_x11::X11Display;
    use gdk4_x11::x11::xlib;
    use gtk::gdk;
    use gtk::prelude::*;
    use kukka_core::config::HotkeyScreen;

    use super::{KukkaWindow, Rect, x11_surface};

    /// `_NET_WM_DESKTOP` value for "every desktop".
    const ALL_DESKTOPS: u32 = 0xFFFF_FFFF;

    thread_local! {
        static XLIB: Option<xlib::Xlib> = xlib::Xlib::open().ok();
    }

    /// Moves the top-left corner of `win` to `rect`; the size is GTK's.
    pub fn move_to(win: &KukkaWindow, rect: Rect) {
        let (Some(surface), Some(display)) = (x11_surface(win), x11_display()) else {
            return;
        };
        let scale = win.scale_factor();
        XLIB.with(|xlib| {
            let Some(xlib) = xlib else { return };
            // SAFETY: the display and the window are GDK's and alive; Xlib calls run on
            // the UI thread, as GDK's.
            unsafe {
                let xdisplay = display.xdisplay();
                (xlib.XMoveWindow)(xdisplay, surface.xid(), rect.x * scale, rect.y * scale);
                (xlib.XFlush)(xdisplay);
            }
        });
    }

    /// `_NET_WM_DESKTOP`: every desktop, or the one in use.
    #[allow(deprecated)]
    pub fn set_all_workspaces(win: &KukkaWindow, all: bool) {
        if let Some(surface) = x11_surface(win) {
            if all {
                surface.move_to_desktop(ALL_DESKTOPS);
            } else {
                surface.move_to_current_desktop();
            }
        }
    }

    /// The monitor for `screen`: with the pointer, with the active window
    /// (`_NET_ACTIVE_WINDOW`), or the primary one.
    pub fn monitor(display: &gdk::Display, screen: HotkeyScreen) -> Option<gdk::Monitor> {
        let x11 = display.downcast_ref::<X11Display>()?;
        let point = match screen {
            #[allow(deprecated)]
            HotkeyScreen::Primary => return Some(x11.primary_monitor()),
            HotkeyScreen::Pointer => pointer(x11),
            HotkeyScreen::Focused => active_window_center(x11),
        };
        let scale = super::first_monitor().map_or(1, |m| m.scale_factor());
        let (x, y) = point.map(|(x, y)| (x / scale, y / scale))?;
        let monitors = display.monitors();
        (0..monitors.n_items())
            .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
            .find(|m| m.geometry().contains_point(x, y))
    }

    fn x11_display() -> Option<X11Display> {
        gdk::Display::default()?.downcast::<X11Display>().ok()
    }

    /// The pointer on the root window, in device pixels.
    fn pointer(display: &X11Display) -> Option<(i32, i32)> {
        XLIB.with(|xlib| {
            let xlib = xlib.as_ref()?;
            let (mut root, mut child): (c_ulong, c_ulong) = (0, 0);
            let (mut x, mut y, mut win_x, mut win_y): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
            let mut mask: c_uint = 0;
            // SAFETY: GDK's display and root window; the out pointers are locals.
            let found = unsafe {
                (xlib.XQueryPointer)(
                    display.xdisplay(),
                    display.xrootwindow(),
                    &mut root,
                    &mut child,
                    &mut x,
                    &mut y,
                    &mut win_x,
                    &mut win_y,
                    &mut mask,
                )
            };
            (found != 0).then_some((x, y))
        })
    }

    /// The centre of the window that the window manager says is active, in device pixels.
    fn active_window_center(display: &X11Display) -> Option<(i32, i32)> {
        let atom = gdk4_x11::x11_get_xatom_by_name_for_display(display, "_NET_ACTIVE_WINDOW");
        XLIB.with(|xlib| {
            let xlib = xlib.as_ref()?;
            // The active window can go away between the calls: ignore X errors.
            display.error_trap_push();
            // SAFETY: GDK's display; Xlib allocates `data`, which is freed here.
            let center = unsafe {
                let xdisplay = display.xdisplay();
                let (mut kind, mut format, mut items, mut after) = (0, 0, 0, 0);
                let mut data: *mut c_uchar = std::ptr::null_mut();
                let status = (xlib.XGetWindowProperty)(
                    xdisplay,
                    display.xrootwindow(),
                    atom,
                    0,
                    1,
                    xlib::False,
                    xlib::XA_WINDOW,
                    &mut kind,
                    &mut format,
                    &mut items,
                    &mut after,
                    &mut data,
                );
                let active = (status == xlib::Success as c_int && items == 1 && !data.is_null())
                    .then(|| *data.cast::<c_ulong>());
                if !data.is_null() {
                    (xlib.XFree)(data.cast());
                }
                active.filter(|&w| w != 0).and_then(|window| {
                    let mut attributes: xlib::XWindowAttributes = std::mem::zeroed();
                    let (mut x, mut y, mut child) = (0, 0, 0);
                    let ok = (xlib.XGetWindowAttributes)(xdisplay, window, &mut attributes) != 0
                        && (xlib.XTranslateCoordinates)(
                            xdisplay,
                            window,
                            display.xrootwindow(),
                            0,
                            0,
                            &mut x,
                            &mut y,
                            &mut child,
                        ) != 0;
                    ok.then(|| (x + attributes.width / 2, y + attributes.height / 2))
                })
            };
            display.error_trap_pop_ignored();
            center
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 1920,
        y: 0,
        width: 1600,
        height: 1000,
    };
    /// A top bar of 32 pixels, as GNOME's.
    const WORK: Rect = Rect {
        x: 1920,
        y: 32,
        width: 1600,
        height: 968,
    };

    #[test]
    fn frames_for_each_position() {
        let at = |position| frame(position, 40, WORK, SCREEN);
        assert_eq!(
            at(HotkeyPosition::Top),
            Rect {
                x: 1920,
                y: 32,
                width: 1600,
                height: 387
            }
        );
        assert_eq!(
            at(HotkeyPosition::Bottom),
            Rect {
                x: 1920,
                y: 613,
                width: 1600,
                height: 387
            }
        );
        assert_eq!(
            at(HotkeyPosition::Left),
            Rect {
                x: 1920,
                y: 32,
                width: 640,
                height: 968
            }
        );
        assert_eq!(
            at(HotkeyPosition::Right),
            Rect {
                x: 2880,
                y: 32,
                width: 640,
                height: 968
            }
        );
        assert_eq!(
            at(HotkeyPosition::Center),
            Rect {
                x: 2400,
                y: 323,
                width: 640,
                height: 387
            }
        );
        assert_eq!(at(HotkeyPosition::Fullscreen), SCREEN);
        // 100 % of an edge position is the whole work area.
        assert_eq!(frame(HotkeyPosition::Bottom, 100, WORK, SCREEN), WORK);
    }

    #[test]
    fn slides_start_off_the_edge() {
        let top = frame(HotkeyPosition::Top, 40, WORK, SCREEN);
        assert_eq!(
            slide_start(HotkeyPosition::Top, top),
            Some(Rect { y: 32 - 387, ..top })
        );
        let right = frame(HotkeyPosition::Right, 40, WORK, SCREEN);
        assert_eq!(
            slide_start(HotkeyPosition::Right, right),
            Some(Rect {
                x: 2880 + 640,
                ..right
            })
        );
        assert_eq!(slide_start(HotkeyPosition::Center, top), None);
        assert_eq!(slide_start(HotkeyPosition::Fullscreen, top), None);
    }

    /// Two screens side by side: a slide that starts on the other screen does not stay.
    #[test]
    fn slide_starts_overlap_the_screen_next_to_the_edge() {
        let right_screen = Rect {
            x: 1600,
            y: 0,
            width: 1280,
            height: 800,
        };
        // Right on the left screen (frame 960,32 640x968) starts on the right screen.
        let start = Rect {
            x: 1600,
            y: 32,
            width: 640,
            height: 968,
        };
        assert!(overlap(start, right_screen));
        // The frame itself only touches it.
        assert!(!overlap(Rect { x: 960, ..start }, right_screen));
        // Top starts above the screens, and Bottom of the right screen below it.
        assert!(!overlap(
            Rect {
                y: -387,
                height: 387,
                ..right_screen
            },
            right_screen
        ));
        assert!(!overlap(
            Rect {
                y: 800,
                ..right_screen
            },
            right_screen
        ));
    }

    /// The extension applies on GNOME on Wayland only.
    #[test]
    fn extension_only_on_gnome() {
        let session = |x11: bool, layer_shell: bool, current_desktop: &str| {
            Desktop::of(
                x11,
                layer_shell,
                gnome_keys::is_gnome(Some(current_desktop)),
            )
        };
        let uses = |desktop: Desktop| desktop.uses_extension();
        assert!(uses(session(false, false, "GNOME")));
        assert!(uses(session(false, false, "ubuntu:GNOME")));
        assert!(!uses(session(false, true, "KDE")));
        assert!(!uses(session(false, true, "sway")));
        assert!(!uses(session(false, true, "Hyprland")));
        // GNOME on X11 (Ubuntu on Xorg): kukka places the window with Xlib.
        assert!(!uses(session(true, false, "ubuntu:GNOME")));
        assert!(!uses(session(false, false, "Weston")));
        assert!(!uses(session(false, false, "")));
    }

    #[test]
    fn desktops_from_the_session() {
        assert_eq!(Desktop::of(true, false, true), Desktop::X11);
        assert_eq!(Desktop::of(false, true, false), Desktop::LayerShell);
        assert_eq!(Desktop::of(false, false, true), Desktop::Gnome);
        assert_eq!(Desktop::of(false, false, false), Desktop::OtherWayland);
    }

    #[test]
    fn notes_name_only_the_options_without_effect() {
        let keys = [
            "shortcut",
            "position",
            "screen",
            "size",
            "animation_ms",
            "hide_on_focus_loss",
            "all_workspaces",
            "profile",
        ];
        let noted = |desktop: Desktop| -> Vec<&str> {
            keys.into_iter()
                .filter(|key| desktop.note(key, false).is_some())
                .collect()
        };
        assert_eq!(noted(Desktop::X11), Vec::<&str>::new());
        assert_eq!(
            noted(Desktop::Gnome),
            ["position", "screen", "animation_ms", "all_workspaces"]
        );
        assert_eq!(
            noted(Desktop::OtherWayland),
            ["position", "screen", "animation_ms", "all_workspaces"]
        );
        assert_eq!(noted(Desktop::LayerShell), ["screen", "all_workspaces"]);
        // With the GNOME Shell extension every option works on GNOME; the animation is
        // GNOME's, unless it is Off. The extension changes nothing elsewhere.
        let with_extension: Vec<&str> = keys
            .into_iter()
            .filter(|key| Desktop::Gnome.note(key, true).is_some())
            .collect();
        assert_eq!(with_extension, ["animation_ms"]);
        assert_eq!(
            Desktop::Gnome.note("animation_ms", true),
            Some("GNOME animates it unless it is Off.")
        );
        assert_eq!(
            Desktop::LayerShell.note("screen", true),
            Desktop::LayerShell.note("screen", false)
        );
        // One short sentence each, in words a user knows.
        for desktop in [Desktop::Gnome, Desktop::OtherWayland, Desktop::LayerShell] {
            for (key, extension) in keys.into_iter().flat_map(|key| [(key, false), (key, true)]) {
                if let Some(note) = desktop.note(key, extension) {
                    assert!(
                        note.ends_with('.') && note.matches(". ").count() == 0,
                        "{note}"
                    );
                    assert!(note.len() <= 50, "{note}");
                    assert!(!note.to_lowercase().contains("wayland"), "{note}");
                    assert!(!note.contains("layer"), "{note}");
                }
            }
        }
    }
}
