//! The quick terminal (hotkey window): how each `[hotkey]` option works on this desktop.
//!
//! - wlr-layer-shell (KDE Plasma, Sway, Hyprland): a layer surface anchored to `position`.
//! - X11: pytty sizes the window for the work area of the chosen screen and moves it there
//!   with Xlib after each map (GTK 4 has no move call).
//! - GNOME on Wayland and other Wayland desktops without layer-shell: the compositor places
//!   every new window itself (Mutter: on the screen with the pointer), so pytty sets only
//!   the size for `position`, or full screen.
//!
//! On the first two it slides in and out from its edge over `animation_ms` ([`Slide`]); with
//! 0 it shows and hides at once. On GNOME the GNOME Shell extension (`gnome_extension`)
//! places the window and always skips GNOME's open and close animations so show and hide are
//! always instant.
//! [`Desktop::note`] gives the preferences one sentence for each option that has no effect
//! here, and one for the row "Restored windows". The window has no title bar on each
//! desktop: it is a panel, not a document window.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, LayerShell};
use pytty_core::config::{HotkeyConfig, HotkeyPosition, HotkeyScreen};
use pytty_core::hotkey_frame::{Cells, Frame, Length, hotkey_frame, hotkey_lengths};
use pytty_core::window_placement::WindowScreen;

use super::app::with_ws;
use super::window::PyTTYWindow;
use super::{gnome_extension, gnome_keys};

/// What the desktop lets pytty do with the quick terminal.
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

    /// Whether pytty's GNOME Shell extension places the hotkey window here: GNOME on
    /// Wayland only. On every other desktop pytty places it itself (layer-shell, Xlib) or
    /// cannot, and nothing of the extension runs (`gnome_extension`).
    pub fn uses_extension(self) -> bool {
        self == Desktop::Gnome
    }

    /// The sentence that the preferences row of option `key` (`hotkey.position`...) adds on
    /// this desktop: why a `[hotkey]` option has no effect here and what happens instead, or
    /// who places a restored window (`restore.window_frame`). `None`: the option works, also
    /// where the active GNOME Shell extension (`extension`) places the windows. The notes of
    /// `[hotkey]` are short, so that the value of a drop-down row stays in view beside them.
    pub fn note(self, key: &str, extension: bool) -> Option<&'static str> {
        use Desktop::*;
        // The extension places the windows and always skips GNOME's open and close
        // animations for the hotkey window, so animation_ms has no effect on GNOME.
        if extension && self.uses_extension() {
            return (key == "hotkey.animation_ms")
                .then_some("No effect on GNOME: always instant show and hide.");
        }
        Some(match (self, key) {
            (Gnome, "hotkey.position") => "GNOME chooses the place; this sets the shape.",
            (OtherWayland, "hotkey.position") => {
                "The desktop picks the place; this sets the shape."
            }
            (Gnome, "hotkey.screen") => "No effect: GNOME uses the pointer's screen.",
            (OtherWayland, "hotkey.screen") => "No effect: the desktop chooses the screen.",
            (LayerShell, "hotkey.screen") => "The desktop chooses for Pointer and Focused.",
            (Gnome, "hotkey.animation_ms") => "No effect: GNOME has its own animation.",
            (OtherWayland, "hotkey.animation_ms") => {
                "No effect: the desktop has its own animation."
            }
            (Gnome, "hotkey.all_workspaces") => {
                "No effect: GNOME opens it on the workspace in use."
            }
            (OtherWayland, "hotkey.all_workspaces") => {
                "No effect: it opens on the workspace in use."
            }
            (LayerShell, "hotkey.all_workspaces") => "No effect: it shows on every workspace here.",
            (Gnome, "restore.window_frame") => {
                "GNOME chooses the screen and the place without the PyTTY extension."
            }
            (_, "restore.window_frame") => "The desktop chooses the place.",
            _ => return None,
        })
    }
}

/// Adapts the preferences row of option `key` (`hotkey.position`...) to this desktop: "Off"
/// for an animation of 0, and the note under `help` ([`Desktop::note`]), kept current while
/// the GNOME Shell extension comes and goes.
pub fn adapt_row(row: &adw::ActionRow, key: &str, help: &str) {
    let desktop = Desktop::current();
    if key == "hotkey.animation_ms"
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

/// Whether pytty slides the quick terminal: `none` (it shows and hides at once), `ready`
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

/// The height and the width of the quick terminal, as the frame rule takes them.
pub type Lengths = (Length, Length);

/// The height and the width of the quick terminal `win` (`None`: not made yet) for `config`
/// on `monitor`: rows and columns in the cells of its font at the scale of that screen, with
/// the padding and the frame of the window (`hotkey_lengths`). The tab bar is not counted:
/// it shows only with two tabs or more, and then the terminal gets fewer rows.
pub fn lengths(
    win: Option<&PyTTYWindow>,
    config: &HotkeyConfig,
    monitor: Option<&gdk::Monitor>,
) -> Lengths {
    let scale = screen_scale(win, monitor);
    let (font, padding) = with_ws(|ws| {
        let window = win.and_then(PyTTYWindow::id);
        (ws.hotkey_font_config(window), ws.config().window.padding)
    });
    let (width, height) = match pytty_render::cell_metrics(&font, scale as f32) {
        Ok(metrics) => (metrics.cell_width, metrics.cell_height),
        Err(err) => {
            glib::g_warning!("pytty", "quick terminal cells: {err}");
            (8, 16)
        }
    };
    // The renderer rounds the padding to device pixels on each side.
    let padding = 2 * (f64::from(padding) * scale).round() as u32;
    let (frame_width, frame_height) = win.map_or((0, 0), window_frame);
    let device = |logical: i32| (f64::from(logical) * scale).round() as u32;
    let cells = Cells {
        width,
        height,
        extra_width: padding + device(frame_width),
        extra_height: padding + device(frame_height),
        scale,
    };
    hotkey_lengths(config, cells)
}

/// The scale at which the quick terminal draws on `monitor`: the scale of its surface there
/// when it shows on it, else the last one seen there, else the scale of the monitor. GDK
/// gives a monitor of the physical layout of Mutter (GNOME without fractional scaling) the
/// scale 1, but the window draws at the scale of the monitor.
fn screen_scale(win: Option<&PyTTYWindow>, monitor: Option<&gdk::Monitor>) -> f64 {
    let Some(monitor) = monitor else {
        return 1.0;
    };
    let key = monitor.connector().map(String::from).unwrap_or_default();
    let shown = win
        .filter(|win| win.is_mapped() && current_monitor(win).as_ref() == Some(monitor))
        .and_then(|win| win.surface())
        .map(|surface| surface.scale());
    match shown {
        Some(scale) => {
            SURFACE_SCALES.with_borrow_mut(|scales| scales.insert(key, scale));
            scale
        }
        None => SURFACE_SCALES
            .with_borrow(|scales| scales.get(&key).copied())
            .unwrap_or_else(|| monitor.scale()),
    }
}

/// What the window adds to its tabs in logical pixels, across and along: its CSS border and
/// padding (GTK draws a frame of 5 pixels at each side on X11 without a compositor), and what
/// the area of the top bars adds around them. The row of the tabs and the banner rows (the
/// config problems, the notice of a newer build) do not count: they take rows from the
/// terminal while they show (ADR 0001).
fn window_frame(win: &PyTTYWindow) -> (i32, i32) {
    use gtk::Orientation::Vertical;
    let Some(content) = win.content() else {
        return (0, 0);
    };
    // The allocation of a window does not include its frame, and its size request depends on
    // the layout in progress: read its CSS box.
    #[allow(deprecated)]
    let (border, padding) = {
        let style = win.style_context();
        (style.border(), style.padding())
    };
    let sum = |sides: [i16; 4]| sides.into_iter().map(i32::from).sum::<i32>();
    let across = sum([
        border.left(),
        border.right(),
        padding.left(),
        padding.right(),
    ]);
    let along = sum([
        border.top(),
        border.bottom(),
        padding.top(),
        padding.bottom(),
    ]);
    let natural = |widget: &gtk::Widget| widget.measure(Vertical, -1).1;
    // The layout of a hidden window can be from an earlier state of its bars.
    let laid_out = win.is_mapped() && content.height() > 0;
    let height = |widget: &gtk::Widget| match laid_out {
        true => widget.height(),
        false => natural(widget),
    };
    // Not `is_visible`: that is false for each widget of a hidden window.
    let row = &win.top_row().root;
    let top_row = if row.get_visible() {
        height(row.upcast_ref())
    } else {
        0
    };
    let banners: i32 = win.shown_banners().iter().map(&height).sum();
    let tabs: gtk::Widget = win.tab_view().upcast();
    let above = (height(&content) - height(&tabs) - top_row - banners).max(0);
    (across, along + above)
}

/// Where the quick terminal goes for `position` and its `lengths`: `work` is the part of
/// the screen without panels and docks, `screen` the whole screen. The rule of the core
/// ([`hotkey_frame`]), which the other frontends and the GNOME Shell extension use too.
pub fn frame(position: HotkeyPosition, lengths: Lengths, work: Rect, screen: Rect) -> Rect {
    let to_frame = |r: Rect| {
        Frame::new(
            f64::from(r.x),
            f64::from(r.y),
            f64::from(r.width),
            f64::from(r.height),
        )
    };
    let (height, width) = lengths;
    let f = hotkey_frame(position, height, width, to_frame(work), to_frame(screen));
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
    monitors()
        .iter()
        .filter(|&other| other != monitor)
        .all(|other| !overlap(start, Rect::from(other.geometry())))
}

/// How the quick terminal slides in from its edge: on X11 pytty moves the window from `from`
/// to `to`; with layer-shell it moves the margin of the anchored `edge` from about `-extent`
/// to 0.
#[derive(Clone, Copy)]
enum Slide {
    Move { from: Rect, to: Rect },
    Margin { edge: Edge, extent: i32 },
}

impl Slide {
    /// Puts the window at `t` of the way in: 0 is out of view, 1 is in place.
    fn step(self, win: &PyTTYWindow, t: f64) {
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
    /// The `[hotkey]` config that the window has, with its height and width.
    static APPLIED: RefCell<Option<(HotkeyConfig, Lengths)>> = const { RefCell::new(None) };
    /// The scale of the surface of the quick terminal on each monitor (by connector) where
    /// it showed (`screen_scale`).
    static SURFACE_SCALES: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
}

/// Makes `win` the quick terminal: no title bar, the desktop's way to place it, and hiding
/// when it loses the focus. Then [`prepare`] sizes it for its first show.
pub fn setup(win: &PyTTYWindow) {
    use gtk4_layer_shell::{KeyboardMode, Layer};

    win.add_css_class("quick-terminal");
    win.set_hide_on_close(true);
    win.set_decorated(false);
    win.top_row().show_only_tabs();
    // No menu bar: the window is the hotkey window now (`hides_on_close`).
    win.apply_menu_bar();
    let desktop = Desktop::current();
    glib::g_info!("pytty", "quick terminal: {:?}", desktop);
    match desktop {
        Desktop::LayerShell => {
            win.init_layer_shell();
            win.set_namespace(Some("pytty-quick-terminal"));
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
pub fn present(win: &PyTTYWindow) {
    if !win.is_visible() {
        prepare(win);
    }
    win.present();
}

/// Hides the quick terminal; it slides out first where it slides in.
pub fn hide(win: &PyTTYWindow) {
    match SLIDE.get() {
        Some(slide) => animate(win, slide, true, |win| win.set_visible(false)),
        None => win.set_visible(false),
    }
}

/// The window mapped: it slides in from its edge, if it has a slide.
fn slide_in(win: &PyTTYWindow) {
    if let Some(slide) = SLIDE.get() {
        slide.step(win, 0.0);
        animate(win, slide, false, |_| {});
    }
}

/// The config or the font size changed: when `[hotkey]` or the size of its rows and
/// columns changed, a quick terminal on screen takes the new place and size at once; a
/// hidden one takes them when it shows.
pub fn config_changed(win: &PyTTYWindow) {
    let config = hotkey();
    let monitor = current_monitor(win);
    let shown = (
        config.clone(),
        lengths(Some(win), &config, monitor.as_ref()),
    );
    if win.is_visible() && APPLIED.with_borrow(|applied| applied.as_ref() != Some(&shown)) {
        apply(win, &config, monitor);
    } else {
        gnome_extension::placement_changed();
    }
}

/// Applies the config on `monitor` after the frame of the compositor's change in progress (a
/// new screen, the end of full screen): GTK lays out that frame in the compositor's size and
/// keeps it as the default size, which would undo a size set before.
fn apply_soon(win: &PyTTYWindow, monitor: Option<gdk::Monitor>) {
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

fn current_monitor(win: &PyTTYWindow) -> Option<gdk::Monitor> {
    let surface = win.surface()?;
    WidgetExt::display(win).monitor_at_surface(&surface)
}

fn hotkey() -> HotkeyConfig {
    with_ws(|ws| ws.config().hotkey.clone())
}

/// The height and the width of the quick terminal now, for the GNOME Shell extension: on the
/// screen where it shows, else on the screen where it will show.
pub fn lengths_now() -> Lengths {
    let config = hotkey();
    let win = super::app::PyTTYApplication::get().and_then(|app| app.quick_window());
    let monitor = win
        .as_ref()
        .filter(|win| win.is_mapped())
        .and_then(current_monitor)
        .or_else(|| chosen_monitor(&config));
    lengths(win.as_ref(), &config, monitor.as_ref())
}

/// Before a show: the config on the screen of `[hotkey] screen`.
fn prepare(win: &PyTTYWindow) {
    let config = hotkey();
    let monitor = chosen_monitor(&config);
    apply(win, &config, monitor);
}

/// Applies `config` to `win` on `monitor` (`None`: the first one).
fn apply(win: &PyTTYWindow, config: &HotkeyConfig, monitor: Option<gdk::Monitor>) {
    let Some(monitor) = monitor.or_else(first_monitor) else {
        return;
    };
    let lengths = lengths(Some(win), config, Some(&monitor));
    APPLIED.set(Some((config.clone(), lengths)));
    // The extension gets the pixels of this screen and this font.
    gnome_extension::placement_changed();
    let screen = Rect::from(monitor.geometry());
    match Desktop::current() {
        Desktop::LayerShell => layer_shell(win, config, lengths, &monitor),
        Desktop::X11 => {
            let work = monitor
                .downcast_ref::<gdk4_x11::X11Monitor>()
                .map_or(screen, |m| m.workarea().into());
            let frame = frame(config.position, lengths, work, screen);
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
                let frame = frame(config.position, lengths, screen, screen);
                win.set_default_size(frame.width, frame.height);
            }
        }
    }
}

fn layer_shell(win: &PyTTYWindow, config: &HotkeyConfig, lengths: Lengths, monitor: &gdk::Monitor) {
    let screen = Rect::from(monitor.geometry());
    let frame = frame(config.position, lengths, screen, screen);
    let anchors = layer_anchors(config.position, frame, screen);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        win.set_anchor(edge, anchors.contains(&edge));
        win.set_margin(edge, 0);
    }
    // `pointer` and `focused` leave the choice to the compositor (its focused output).
    win.set_monitor(match config.screen {
        HotkeyScreen::Primary => Some(monitor),
        HotkeyScreen::Pointer | HotkeyScreen::Focused => None,
    });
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

/// The edges that a layer surface at `position` with `frame` on `screen` is anchored to.
/// First the edge that it slides in from; then the two edges across, when it is as wide (or
/// as high) as the screen, so that it fills the part that the desktop leaves free. A
/// smaller window is anchored to its edge only, and the compositor centres it along that
/// edge.
fn layer_anchors(position: HotkeyPosition, frame: Rect, screen: Rect) -> Vec<Edge> {
    let wide = frame.width >= screen.width;
    let high = frame.height >= screen.height;
    let (edge, across) = match position {
        HotkeyPosition::Top => (Edge::Top, wide.then_some([Edge::Left, Edge::Right])),
        HotkeyPosition::Bottom => (Edge::Bottom, wide.then_some([Edge::Left, Edge::Right])),
        HotkeyPosition::Left => (Edge::Left, high.then_some([Edge::Top, Edge::Bottom])),
        HotkeyPosition::Right => (Edge::Right, high.then_some([Edge::Top, Edge::Bottom])),
        HotkeyPosition::Center => return Vec::new(),
        HotkeyPosition::Fullscreen => {
            return vec![Edge::Top, Edge::Bottom, Edge::Left, Edge::Right];
        }
    };
    std::iter::once(edge)
        .chain(across.into_iter().flatten())
        .collect()
}

/// The monitor for `[hotkey] screen`. On X11 pytty asks the X server; on Wayland a client
/// cannot know the pointer or the focused window of another app, so it is the monitor of
/// the active pytty window, else the first one (the compositor chooses, see
/// [`Desktop::note`]).
fn chosen_monitor(config: &HotkeyConfig) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    if Desktop::current() == Desktop::X11 {
        return x11::monitor(&display, config.screen);
    }
    if config.screen == HotkeyScreen::Primary {
        return first_monitor();
    }
    let app = super::app::PyTTYApplication::get()?;
    let active = app.active_window()?.surface()?;
    display.monitor_at_surface(&active)
}

fn first_monitor() -> Option<gdk::Monitor> {
    monitors().into_iter().next()
}

/// The monitors of the default display.
fn monitors() -> Vec<gdk::Monitor> {
    gdk::Display::default().map_or_else(Vec::new, |display| {
        display.monitors().iter().filter_map(Result::ok).collect()
    })
}

/// The monitor with `connector` (a GDK index is not a Mutter index: only the connector maps
/// one to the other).
pub fn monitor_of(connector: &str) -> Option<gdk::Monitor> {
    monitors()
        .into_iter()
        .find(|m| m.connector().as_deref() == Some(connector))
}

/// The monitors of the default display as the core's connected screens: the screens for a
/// desktop where no GNOME Shell extension sends them.
pub fn gdk_screens() -> Vec<WindowScreen> {
    monitors()
        .iter()
        .map(|m| {
            window_screen(
                m.connector().as_deref(),
                m.manufacturer().as_deref(),
                m.model().as_deref(),
                m.geometry(),
                m.scale(),
            )
        })
        .collect()
}

/// A screen of the core from the fields of a GDK monitor: the manufacturer and the model are
/// the EDID vendor and product. GDK has no serial.
pub(super) fn window_screen(
    connector: Option<&str>,
    vendor: Option<&str>,
    product: Option<&str>,
    geometry: gdk::Rectangle,
    scale: f64,
) -> WindowScreen {
    let text = |field: Option<&str>| field.unwrap_or_default().to_owned();
    WindowScreen {
        connector: text(connector),
        vendor: text(vendor),
        product: text(product),
        serial: String::new(),
        x: geometry.x().into(),
        y: geometry.y().into(),
        width: geometry.width().into(),
        height: geometry.height().into(),
        scale,
    }
}

fn x11_surface(win: &PyTTYWindow) -> Option<gdk4_x11::X11Surface> {
    win.surface().and_downcast::<gdk4_x11::X11Surface>()
}

/// Slides `win` in (or `out`) over `animation_ms`, then runs `done`.
fn animate(win: &PyTTYWindow, slide: Slide, out: bool, done: impl Fn(&PyTTYWindow) + 'static) {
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
    use pytty_core::config::HotkeyScreen;

    use super::{PyTTYWindow, Rect, x11_surface};

    /// `_NET_WM_DESKTOP` value for "every desktop".
    const ALL_DESKTOPS: u32 = 0xFFFF_FFFF;

    thread_local! {
        static XLIB: Option<xlib::Xlib> = xlib::Xlib::open().ok();
    }

    /// Moves the top-left corner of `win` to `rect`; the size is GTK's.
    pub fn move_to(win: &PyTTYWindow, rect: Rect) {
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
    pub fn set_all_workspaces(win: &PyTTYWindow, all: bool) {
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
        super::monitors()
            .into_iter()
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

    /// The height and the width that a config with neither option has at `position`.
    fn defaults(position: HotkeyPosition) -> Lengths {
        let config = HotkeyConfig {
            position,
            ..HotkeyConfig::default()
        };
        let cells = Cells {
            width: 10,
            height: 20,
            extra_width: 0,
            extra_height: 0,
            scale: 1.0,
        };
        hotkey_lengths(&config, cells)
    }

    #[test]
    fn frames_for_each_position() {
        let at = |position| frame(position, defaults(position), WORK, SCREEN);
        assert_eq!(
            at(HotkeyPosition::Top),
            Rect {
                x: 2080,
                y: 32,
                width: 1280,
                height: 774
            }
        );
        assert_eq!(
            at(HotkeyPosition::Bottom),
            Rect {
                x: 2080,
                y: 226,
                width: 1280,
                height: 774
            }
        );
        assert_eq!(
            at(HotkeyPosition::Left),
            Rect {
                x: 1920,
                y: 129,
                width: 1280,
                height: 774
            }
        );
        assert_eq!(
            at(HotkeyPosition::Right),
            Rect {
                x: 2240,
                y: 129,
                width: 1280,
                height: 774
            }
        );
        assert_eq!(
            at(HotkeyPosition::Center),
            Rect {
                x: 2080,
                y: 129,
                width: 1280,
                height: 774
            }
        );
        assert_eq!(at(HotkeyPosition::Fullscreen), SCREEN);
        // 100 % of an edge position is the whole work area.
        let whole = (Length::Share(1.0), Length::Share(1.0));
        assert_eq!(frame(HotkeyPosition::Bottom, whole, WORK, SCREEN), WORK);
        // 1200 pixels wide at the top: at the centre of the top edge.
        let narrow = (Length::Share(0.4), Length::Pixels(1200.0));
        assert_eq!(
            frame(HotkeyPosition::Top, narrow, WORK, SCREEN),
            Rect {
                x: 2120,
                y: 32,
                width: 1200,
                height: 387
            }
        );
    }

    /// A layer surface as wide as the screen fills the free part between the side edges; a
    /// narrower one is anchored to its edge only, and the compositor centres it.
    #[test]
    fn layer_surfaces_anchor_across_only_when_they_fill_the_screen() {
        let top = |width| {
            let frame = Rect {
                width,
                height: 400,
                ..SCREEN
            };
            layer_anchors(HotkeyPosition::Top, frame, SCREEN)
        };
        assert_eq!(top(1600), [Edge::Top, Edge::Left, Edge::Right]);
        assert_eq!(top(1200), [Edge::Top]);
        let left = |height| {
            let frame = Rect {
                width: 640,
                height,
                ..SCREEN
            };
            layer_anchors(HotkeyPosition::Left, frame, SCREEN)
        };
        assert_eq!(left(1000), [Edge::Left, Edge::Top, Edge::Bottom]);
        assert_eq!(left(500), [Edge::Left]);
        assert_eq!(
            layer_anchors(HotkeyPosition::Bottom, SCREEN, SCREEN)[0],
            Edge::Bottom
        );
        assert!(layer_anchors(HotkeyPosition::Center, SCREEN, SCREEN).is_empty());
        assert_eq!(
            layer_anchors(HotkeyPosition::Fullscreen, SCREEN, SCREEN).len(),
            4
        );
    }

    #[test]
    fn slides_start_off_the_edge() {
        let top = frame(
            HotkeyPosition::Top,
            defaults(HotkeyPosition::Top),
            WORK,
            SCREEN,
        );
        assert_eq!(
            slide_start(HotkeyPosition::Top, top),
            Some(Rect { y: 32 - 774, ..top })
        );
        let right = frame(
            HotkeyPosition::Right,
            defaults(HotkeyPosition::Right),
            WORK,
            SCREEN,
        );
        assert_eq!(
            slide_start(HotkeyPosition::Right, right),
            Some(Rect {
                x: 2240 + 1280,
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

    #[test]
    fn a_gdk_monitor_is_a_screen_with_no_serial() {
        let geometry = gdk::Rectangle::new(1440, 496, 3008, 1692);
        assert_eq!(
            window_screen(Some("DP-6"), Some("AUS"), Some("PA32QCV"), geometry, 2.0),
            WindowScreen {
                connector: "DP-6".into(),
                vendor: "AUS".into(),
                product: "PA32QCV".into(),
                serial: String::new(),
                x: 1440.0,
                y: 496.0,
                width: 3008.0,
                height: 1692.0,
                scale: 2.0,
            }
        );
        // A field that GDK does not know is empty.
        let unknown = window_screen(None, None, None, gdk::Rectangle::new(0, 0, 800, 600), 1.0);
        assert_eq!(
            unknown,
            WindowScreen {
                width: 800.0,
                height: 600.0,
                scale: 1.0,
                ..WindowScreen::default()
            }
        );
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
        // GNOME on X11 (Ubuntu on Xorg): pytty places the window with Xlib.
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
            "hotkey.shortcut",
            "hotkey.position",
            "hotkey.screen",
            "hotkey.height",
            "hotkey.width",
            "hotkey.animation_ms",
            "hotkey.hide_on_focus_loss",
            "hotkey.all_workspaces",
            "hotkey.profile",
        ];
        let noted = |desktop: Desktop| -> Vec<&str> {
            keys.into_iter()
                .filter(|key| desktop.note(key, false).is_some())
                .collect()
        };
        assert_eq!(noted(Desktop::X11), Vec::<&str>::new());
        assert_eq!(
            noted(Desktop::Gnome),
            [
                "hotkey.position",
                "hotkey.screen",
                "hotkey.animation_ms",
                "hotkey.all_workspaces"
            ]
        );
        assert_eq!(
            noted(Desktop::OtherWayland),
            [
                "hotkey.position",
                "hotkey.screen",
                "hotkey.animation_ms",
                "hotkey.all_workspaces"
            ]
        );
        assert_eq!(
            noted(Desktop::LayerShell),
            ["hotkey.screen", "hotkey.all_workspaces"]
        );
        // With the GNOME Shell extension every option works on GNOME except animation_ms:
        // show and hide are always instant. The extension changes nothing elsewhere.
        let with_extension: Vec<&str> = keys
            .into_iter()
            .filter(|key| Desktop::Gnome.note(key, true).is_some())
            .collect();
        assert_eq!(with_extension, ["hotkey.animation_ms"]);
        assert_eq!(
            Desktop::Gnome.note("hotkey.animation_ms", true),
            Some("No effect on GNOME: always instant show and hide.")
        );
        assert_eq!(
            Desktop::LayerShell.note("hotkey.screen", true),
            Desktop::LayerShell.note("hotkey.screen", false)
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

    /// The row "Restored windows" says who places a restored window where pytty cannot.
    #[test]
    fn restore_note_names_who_places_the_window() {
        let key = "restore.window_frame";
        assert_eq!(
            Desktop::Gnome.note(key, false),
            Some("GNOME chooses the screen and the place without the PyTTY extension.")
        );
        assert_eq!(Desktop::Gnome.note(key, true), None);
        for desktop in [Desktop::OtherWayland, Desktop::LayerShell, Desktop::X11] {
            for extension in [false, true] {
                assert_eq!(
                    desktop.note(key, extension),
                    Some("The desktop chooses the place.")
                );
            }
        }
        assert_eq!(Desktop::Gnome.note("restore.enabled", false), None);
    }
}
