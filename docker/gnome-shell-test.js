// GNOME Shell automation module for the headless test session (`COMPOSITOR=gnome`, see
// session.sh): unsafe mode lets the checks read window frames through org.gnome.Shell.Eval
// and take screenshots, no notification banners cover the windows, and a virtual keyboard
// and pointer give windows the keyboard focus (GTK's "active" state) and a pointer position.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

let devices = [];

export function init() {
    Main.messageTray.bannerBlocked = true;
    global.context.unsafe_mode = true;
    // The pointer starts at 0,0, the hot corner: its first move would show the overview,
    // which hides each window.
    new Gio.Settings({schema_id: 'org.gnome.desktop.interface'})
        .set_boolean('enable-hot-corners', false);
    const seat = Clutter.get_default_backend().get_default_seat();
    devices = [Clutter.InputDeviceType.KEYBOARD_DEVICE, Clutter.InputDeviceType.POINTER_DEVICE]
        .map(type => seat.create_virtual_device(type));
    // For Eval: pyttyPointerTo(x, y) moves the pointer (docker/quick-frame.sh --pointer). Two
    // times: of the first motion of the virtual pointer, Mutter takes only the y.
    globalThis.pyttyPointerTo = (x, y) => {
        for (let i = 0; i < 2; i++)
            devices[1].notify_absolute_motion(GLib.get_monotonic_time(), x, y);
    };
    globalThis.pyttyWatchEffects = watchEffects;
    globalThis.pyttyWatchFrames = watchFrames;
    globalThis.pyttyPrimary = setPrimary;
    globalThis.pyttyMonitor = switchMonitor;
    globalThis.pyttyLayout = setLayout;
    globalThis.pyttyLayoutResult = () => layoutResult;
    globalThis.pyttyPointerAtCreate = pointerAtCreate;
    globalThis.pyttyPointerHook = () => pointerHook;
    globalThis.pyttyWindows = () => terminalWindows().map(describe).join('; ');
    globalThis.pyttyCentred = () => terminalWindows().map(centredBy).join('; ');
    globalThis.pyttyDesk = desk;
    // Relaunch to Update (restart-places): each terminal window as pyttyWindows gives it,
    // with its workspace ("all" for all of them) and " min" when minimized, sorted, so that
    // the windows of two launches compare. pyttyWatchRemoved() counts from then on the
    // workspaces that GNOME removes (pyttyRemoved()).
    globalThis.pyttyPlaces = () => terminalWindows().map(w => `${describe(w)} ` +
        `${w.is_on_all_workspaces() ? 'all' : `ws${w.get_workspace()?.index()}`}` +
        `${w.minimized ? ' min' : ''}`).sort().join('; ');
    globalThis.pyttyWatchRemoved = () => {
        removed = 0;
        global.workspace_manager.connect('workspace-removed', () => removed++);
    };
    globalThis.pyttyRemoved = () => removed;
    // The workspaces of the windows (window-place-desk): dynamic as on a GNOME desktop (the
    // GNOME 46 image has static ones), and changes of the n-th terminal window.
    globalThis.pyttyDynamicWorkspaces = () => new Gio.Settings({schema_id: 'org.gnome.mutter'})
        .set_boolean('dynamic-workspaces', true);
    globalThis.pyttyWorkspaces = () => global.workspace_manager.n_workspaces;
    globalThis.pyttyToWorkspace = (n, index) =>
        terminalWindows()[n].change_workspace_by_index(index, true);
    globalThis.pyttyShowWorkspace = index => global.workspace_manager
        .get_workspace_by_index(index).activate(global.get_current_time());
    globalThis.pyttyMinimize = n => terminalWindows()[n].minimize();
    // pyttyClose(n): the n-th terminal window asks pytty to close, as its close button does.
    globalThis.pyttyClose = n => terminalWindows()[n].delete(global.get_current_time());
    // pyttyActivate(n): the n-th terminal window shows and gets the focus, as a click on it
    // in the dock: GNOME unminimizes it and goes to its workspace.
    globalThis.pyttyActivate = n => Main.activateWindow(terminalWindows()[n]);
    globalThis.pyttySize = (n, width, height) => {
        const w = terminalWindows()[n];
        const r = w.get_frame_rect();
        w.move_resize_frame(true, r.x, r.y, width, height);
    };
    // pyttyPointerOn(connector): the pointer to the centre of that monitor.
    globalThis.pyttyPointerOn = connector => {
        const g = global.display.get_monitor_geometry(monitorIndex(connector));
        globalThis.pyttyPointerTo(g.x + g.width / 2, g.y + g.height / 2);
    };
    // pyttyPointerAtCreateOn(connector): pyttyPointerAtCreate to the centre of that monitor.
    globalThis.pyttyPointerAtCreateOn = connector => {
        const g = global.display.get_monitor_geometry(monitorIndex(connector));
        pointerAtCreate(g.x + g.width / 2, g.y + g.height / 2);
    };
    // pyttyMove(n, connector, x, y): the n-th terminal window (0 the oldest) to x, y logical
    // pixels from the top left corner of that monitor, as a move of the user.
    globalThis.pyttyMove = (n, connector, x, y) => {
        const index = monitorIndex(connector);
        const g = global.display.get_monitor_geometry(index);
        const f = physicalLayout ? global.display.get_monitor_scale(index) : 1;
        terminalWindows()[n].move_frame(true, g.x + x * f, g.y + y * f);
    };
    // pyttyMaximize(n): GNOME maximizes the n-th terminal window (0 the oldest).
    globalThis.pyttyMaximize = n => {
        const window = terminalWindows()[n];
        if (window.set_unmaximize_flags)
            window.maximize();
        else
            window.maximize(Meta.MaximizeFlags.BOTH);
    };
    // pyttyStrut(connector, height): a panel of `height` logical pixels at the bottom of that
    // monitor that makes its work area smaller, as a dock does; 0 removes it.
    globalThis.pyttyStrut = (connector, height) => {
        strut?.destroy();
        strut = null;
        if (!height)
            return;
        const index = monitorIndex(connector);
        const g = global.display.get_monitor_geometry(index);
        const h = physicalLayout ? height * global.display.get_monitor_scale(index) : height;
        strut = new St.Widget({x: g.x, y: g.y + g.height - h, width: g.width, height: h});
        Main.layoutManager.addChrome(strut, {affectsStruts: true});
    };
    // pyttyKey(name, pressed) presses (true) or releases (false) the key of the keysym `name`
    // (Alt_L, F10, b) on the virtual keyboard (docker/input.sh).
    globalThis.pyttyKey = (name, pressed) => devices[0].notify_keyval(GLib.get_monotonic_time(),
        Clutter[`KEY_${name}`], pressed ? Clutter.KeyState.PRESSED : Clutter.KeyState.RELEASED);
    // pyttyPoint(x, y): the pointer to x, y logical pixels of the newest terminal window.
    globalThis.pyttyPoint = (x, y) => {
        const r = terminalWindows().at(-1).get_frame_rect();
        globalThis.pyttyPointerTo(r.x + x, r.y + y);
    };
    // pyttyClick(x, y): a left click at x, y logical pixels of the newest terminal window.
    globalThis.pyttyClick = (x, y) => {
        globalThis.pyttyPoint(x, y);
        for (const state of [Clutter.ButtonState.PRESSED, Clutter.ButtonState.RELEASED])
            devices[1].notify_button(GLib.get_monotonic_time(), Clutter.BUTTON_PRIMARY, state);
    };
    // pyttyButton(pressed): presses (true) or releases (false) the left button where the
    // pointer is, for a click that a hand holds.
    globalThis.pyttyButton = pressed => {
        devices[1].notify_button(GLib.get_monotonic_time(), Clutter.BUTTON_PRIMARY,
            pressed ? Clutter.ButtonState.PRESSED : Clutter.ButtonState.RELEASED);
    };
}

let strut = null;

// The terminal windows of pytty (each window but Preferences), from the oldest.
function terminalWindows() {
    return global.get_window_actors().map(a => a.meta_window)
        .filter(w => w.get_gtk_application_id() === 'com.perkelelabs.PyTTY' &&
            w.get_title() !== 'Preferences')
        .sort((a, b) => a.get_stable_sequence() - b.get_stable_sequence());
}

// The index of the monitor of a connector (the index changes when a monitor goes away).
function monitorIndex(connector) {
    return global.backend.get_monitor_manager().get_monitor_for_connector(connector);
}

// The connector of a Mutter monitor (the virtual monitors are Meta-<n>).
function connector(index) {
    const manager = global.backend.get_monitor_manager();
    for (let i = 0; i < 8; i++) {
        if (manager.get_monitor_for_connector(`Meta-${i}`) === index)
            return `Meta-${i}`;
    }
    return `?${index}`;
}

// Stage pixels of monitor `index` to logical pixels: the stage has physical pixels in the
// physical layout.
function logical(index, n) {
    return physicalLayout ? Math.round(n / global.display.get_monitor_scale(index)) : n;
}

// For Eval: pyttyWindows() describes each terminal window as pytty's extension reports it:
// "<connector> <x>,<y> <width>x<height> <normal|maximized|fullscreen|other>", the position
// from the top left corner of its monitor, in logical pixels, separated by "; ".
function describe(w) {
    const index = w.get_monitor();
    const g = global.display.get_monitor_geometry(index);
    const r = w.get_frame_rect();
    const l = n => logical(index, n);
    let state = 'normal';
    if (w.is_fullscreen())
        state = 'fullscreen';
    else if (w.maximized_horizontally && w.maximized_vertically)
        state = 'maximized';
    else if (w.maximized_horizontally || w.maximized_vertically)
        state = 'other';
    return `${connector(index)} ${l(r.x - g.x)},${l(r.y - g.y)} ${l(r.width)}x${l(r.height)} ` +
        state;
}

// For Eval: pyttyDesk() gives the workspaces of the terminal windows, each window by its size:
// "ws<index>: <the windows that show, from the bottom of the stack>" for each workspace with
// a window, "min: <the minimized windows>", and "focus: <the window with the focus>", separated
// by " | ". The sizes are the frames in logical pixels.
let removed = null;

function desk() {
    const windows = terminalWindows();
    const size = w => {
        const r = w.get_frame_rect();
        return `${logical(w.get_monitor(), r.width)}x${logical(w.get_monitor(), r.height)}`;
    };
    const parts = [];
    const stack = global.display.sort_windows_by_stacking(windows);
    for (let i = 0; i < global.workspace_manager.n_workspaces; i++) {
        const on = stack.filter(w => !w.minimized && w.get_workspace()?.index() === i);
        if (on.length)
            parts.push(`ws${i}: ${on.map(size).join(',')}`);
    }
    const minimized = windows.filter(w => w.minimized);
    parts.push(`min: ${minimized.map(w => `${size(w)} ws${w.get_workspace()?.index()}`)
        .join(',') || 'none'}`);
    const focus = global.display.focus_window;
    parts.push(`focus: ${windows.includes(focus) ? size(focus) : 'none'}`);
    return parts.join(' | ');
}

// For Eval: pyttyCentred() gives, for each terminal window, "<connector> <dx>,<dy>": how far
// its frame is from the centre of the work area of its monitor (0,0 centred, 32,32 one step
// of the cascade, in logical pixels), separated by "; ". The centre is rounded in logical
// pixels, as the extension rounds it (frame.js).
function centredBy(w) {
    const index = w.get_monitor();
    const a = w.get_work_area_for_monitor(index);
    const r = w.get_frame_rect();
    const f = physicalLayout ? global.display.get_monitor_scale(index) : 1;
    const off = (from, room) => Math.round(from / f - Math.round(room / f / 2));
    return `${connector(index)} ${off(r.x - a.x, a.width - r.width)},` +
        `${off(r.y - a.y, a.height - r.height)}`;
}

// For Eval: pyttyPointerAtCreate(x, y) moves the pointer to x, y when Mutter creates its next
// window: after Mutter gave the window the monitor of the pointer, before its first buffer
// (GNOME places a window on the monitor of the pointer at its first show).
// pyttyPointerHook() reads "armed", or "fired: created on monitor <n>, pointer to <x>,<y>".
let pointerHook = 'none';
function pointerAtCreate(x, y) {
    pointerHook = 'armed';
    const id = global.display.connect('window-created', (_display, window) => {
        global.display.disconnect(id);
        globalThis.pyttyPointerTo(x, y);
        pointerHook = `fired: created on monitor ${window.get_monitor()}, pointer to ${x},${y}`;
    });
}

// For Eval: pyttyLayout([{scale, x, y, primary}, ...]) sets the scale, the origin (logical
// pixels) and the primary flag of each monitor, in the order of their connectors (Meta-0,
// Meta-1...), through org.gnome.Mutter.DisplayConfig.ApplyMonitorsConfig (temporary, logical
// layout mode, as on a desktop with fractional scaling). Each scale becomes the nearest one
// that Mutter supports for the mode (1.5 can be 1.5009...). GNOME 46 has fractional scales
// and the logical layout mode only with Mutter's experimental feature
// scale-monitor-framebuffer: pyttyLayout turns it on first. With PYTTY_LAYOUT=physical (the
// environment of GNOME Shell) it sets the physical layout mode instead, as on a desktop with
// no fractional scaling: each scale becomes the nearest whole one that Mutter supports, and
// the monitors are in one row in the order of their x. pyttyLayoutResult() reads "pending",
// "ok" or "error: <message>" (`docker/quick-frame.sh --check` waits for "ok").
const physicalLayout = GLib.getenv('PYTTY_LAYOUT') === 'physical';
let layoutResult = 'none';
function setLayout(monitors) {
    layoutResult = 'pending';
    const fail = e => (layoutResult = `error: ${e.message ?? e}`);
    const call = (method, parameters, done) => Gio.DBus.session.call(
        'org.gnome.Mutter.DisplayConfig', '/org/gnome/Mutter/DisplayConfig',
        'org.gnome.Mutter.DisplayConfig', method, parameters, null, Gio.DBusCallFlags.NONE, -1,
        null, (bus, result) => {
            try {
                done(bus.call_finish(result));
            } catch (e) {
                fail(e);
            }
        });
    const apply = () => call('GetCurrentState', null, reply => {
        const [serial, outputs, , properties] = reply.deepUnpack();
        const changes = properties['supports-changing-layout-mode']?.unpack();
        if (!changes && !physicalLayout) {
            // Mutter reconfigures the monitors when it reads the new value.
            const id = Main.layoutManager.connect('monitors-changed', () => {
                Main.layoutManager.disconnect(id);
                apply();
            });
            const settings = new Gio.Settings({schema_id: 'org.gnome.mutter'});
            settings.set_strv('experimental-features',
                [...settings.get_strv('experimental-features'), 'scale-monitor-framebuffer']);
            return;
        }
        const config = outputs.map(([[connector], modes], i) => {
            const mode = modes.find(m => m[6]['is-current']?.unpack());
            const {scale, x, y, primary} = monitors[i];
            const scales = mode[5].filter(s => !physicalLayout || Number.isInteger(s));
            const supported = scales.reduce((best, s) =>
                Math.abs(s - scale) < Math.abs(best - scale) ? s : best);
            return [x, y, supported, 0, Boolean(primary), [[connector, mode[0], {}]], mode[1]];
        });
        if (physicalLayout) {
            let left = 0;
            for (const c of [...config].sort((a, b) => a[0] - b[0])) {
                [c[0], c[1]] = [left, 0];
                left += c[6];
            }
        }
        const mode = physicalLayout ? 2 : 1;
        call('ApplyMonitorsConfig', new GLib.Variant('(uua(iiduba(ssa{sv}))a{sv})',
            [serial, 1, config.map(c => c.slice(0, 6)),
                changes ? {'layout-mode': new GLib.Variant('u', mode)} : {}]),
        () => (layoutResult = 'ok'));
    });
    apply();
}

// For Eval: pyttyPrimary(index) makes monitor `index` the primary monitor and keeps the place
// of each monitor (org.gnome.Mutter.DisplayConfig.ApplyMonitorsConfig, temporary). At start
// Mutter makes the monitor with the most pixels primary, so this is the way to a narrow
// primary monitor. The calls are asynchronous: the shell that runs Eval answers them.
function setPrimary(index) {
    const call = (method, parameters, done) => Gio.DBus.session.call(
        'org.gnome.Mutter.DisplayConfig', '/org/gnome/Mutter/DisplayConfig',
        'org.gnome.Mutter.DisplayConfig', method, parameters, null, Gio.DBusCallFlags.NONE, -1,
        null, (bus, result) => done?.(bus.call_finish(result)));
    call('GetCurrentState', null, reply => {
        const [serial, monitors, logical] = reply.deepUnpack();
        const mode = connector => monitors
            .find(([spec]) => spec[0] === connector)[1]
            .find(mode => mode[6]['is-current']?.unpack())[0];
        const config = logical.map(([x, y, scale, transform, , specs], i) =>
            [x, y, scale, transform, i === index,
                specs.map(([connector]) => [connector, mode(connector), {}])]);
        call('ApplyMonitorsConfig', new GLib.Variant('(uua(iiduba(ssa{sv}))a{sv})',
            [serial, 1, config, {}]));
    });
}

// For pyttyMonitor: the order of the monitors from the left at its first call, and the scale
// of each connector when it was last on.
let monitorOrder = null;
const monitorScales = new Map();

// For Eval: pyttyMonitor(index, on, scale) turns the virtual monitor `index` (the order of
// PYTTY_MONITORS: connector Meta-<index>) off or on, with `scale` or the scale that it had,
// through ApplyMonitorsConfig (temporary), as a dock that goes away and comes back. The
// primary monitor stays, or the first one from the left becomes primary. Asynchronous, as
// pyttyPrimary.
// ponytail: one row at y 0 in the order of the first call (a config must have no gap); a
// layout with monitors above each other is not kept.
function switchMonitor(index, on, scale) {
    const call = (method, parameters, done) => Gio.DBus.session.call(
        'org.gnome.Mutter.DisplayConfig', '/org/gnome/Mutter/DisplayConfig',
        'org.gnome.Mutter.DisplayConfig', method, parameters, null, Gio.DBusCallFlags.NONE, -1,
        null, (bus, result) => done?.(bus.call_finish(result)));
    call('GetCurrentState', null, reply => {
        const [serial, monitors, logical, properties] = reply.deepUnpack();
        const physical = properties['layout-mode']?.unpack() === 2;
        const connectors = monitors.map(([spec]) => spec[0]);
        const target = connectors[index];
        monitorOrder ??= [...logical].sort((a, b) => a[0] - b[0])
            .flatMap(([, , , , , specs]) => specs.map(([connector]) => connector));
        const enabled = new Set();
        let primary = null;
        for (const [, , s, , isPrimary, specs] of logical) {
            for (const [connector] of specs) {
                enabled.add(connector);
                monitorScales.set(connector, s);
                if (isPrimary)
                    primary = connector;
            }
        }
        if (on)
            enabled.add(target);
        else
            enabled.delete(target);
        if (scale)
            monitorScales.set(target, scale);
        const list = [...monitorOrder, ...connectors.filter(c => !monitorOrder.includes(c))]
            .filter(c => enabled.has(c));
        if (!enabled.has(primary))
            primary = list[0];
        const flag = (mode, name) => mode[6][name]?.unpack();
        let x = 0;
        const config = list.map(connector => {
            const modes = monitors.find(([spec]) => spec[0] === connector)[1];
            const mode = modes.find(m => flag(m, 'is-current')) ??
                modes.find(m => flag(m, 'is-preferred')) ?? modes[0];
            const s = monitorScales.get(connector) ?? 1;
            const monitor = [x, 0, s, 0, connector === primary, [[connector, mode[0], {}]]];
            x += Math.round(physical ? mode[1] : mode[1] / s);
            return monitor;
        });
        call('ApplyMonitorsConfig', new GLib.Variant('(uua(iiduba(ssa{sv}))a{sv})',
            [serial, 1, config, {}]));
    });
}

// For Eval: pyttyWatchFrames() records, for each pytty window that opens from now on (not the
// Preferences window), each frame that a monitor paints while the window can be seen on it:
// its actor, and the copy that GNOME's size change animation moves from the old place
// (`actor.__animationInfo.clone`, windowManager.js _prepareAnimationInfo). An item can be seen
// when it is mapped, its paint opacity is above 0 and its transformed box overlaps the
// monitor. pyttyFrames(target) reads the newest window 1 s after its map: "shown=<frames>
// wrong=<frames on a monitor other than target> monitors=<monitor>:<frames>,...
// sizes=<frame sizes> map=<size at the map> animated=<yes: a frame was not fully opaque|no>",
// or "pending"; pyttyFramesAt (below) checks each frame against one rectangle.
// pyttyFrameLog() lists its frames and moves: "<ms after map> m<monitor> <actor|clone>
// op=<opacity> <x>,<y> <w>x<h> rect=<frame rect>" (with "hidden" for an item
// that a monitor painted but cannot show), and "<ms> <map|moved|resized> rect=<frame rect>".
function watchFrames() {
    if (globalThis.pyttyFrames)
        return;
    const after = Math.max(0, ...global.get_window_actors()
        .map(a => a.meta_window.get_stable_sequence()));
    const shows = new Map();
    const ms = () => GLib.get_monotonic_time() / 1000;
    const round = v => Math.round(v);
    const rect = window => {
        const r = window.get_frame_rect();
        return `rect=${r.x},${r.y} ${r.width}x${r.height}`;
    };
    const hotkey = window => window.get_stable_sequence() > after &&
        window.get_gtk_application_id() === 'com.perkelelabs.PyTTY' &&
        window.get_title() !== 'Preferences';
    global.window_manager.connect('map', (_wm, actor) => {
        const window = actor.meta_window;
        if (!hotkey(window))
            return;
        const r = window.get_frame_rect();
        const show = {mapped: ms(), size: `${r.width}x${r.height}`, frames: [],
            log: [`0 map ${rect(window)}`]};
        shows.set(window, show);
        for (const [signal, name] of [['position-changed', 'moved'], ['size-changed', 'resized']]) {
            window.connect(signal, () =>
                show.log.push(`${round(ms() - show.mapped)} ${name} ${rect(window)}`));
        }
    });
    const monitorOf = view => {
        const l = view.layout;
        return Main.layoutManager.monitors.findIndex(m => m.x === l.x && m.y === l.y);
    };
    const overlaps = (box, l) => Math.min(box.x + box.w, l.x + l.width) > Math.max(box.x, l.x) &&
        Math.min(box.y + box.h, l.y + l.height) > Math.max(box.y, l.y);
    global.stage.connect('after-paint', (_stage, view) => {
        const now = ms();
        for (const [window, show] of shows) {
            const actor = window.get_compositor_private();
            if (!actor || now - show.mapped > 1500)
                continue;
            const items = [['actor', actor], ['clone', actor.__animationInfo?.clone]];
            for (const [kind, item] of items) {
                if (!item)
                    continue;
                const e = item.get_transformed_extents();
                const box = {x: e.get_x(), y: e.get_y(), w: e.get_width(), h: e.get_height()};
                if (!overlaps(box, view.layout))
                    continue;
                const shown = item.is_mapped() && item.get_paint_opacity() > 0;
                const text = `${round(now - show.mapped)} m${monitorOf(view)} ${kind} ` +
                    `${shown ? '' : 'hidden '}op=${item.get_paint_opacity()} ` +
                    `${round(box.x)},${round(box.y)} ${round(box.w)}x${round(box.h)} ${rect(window)}`;
                show.log.push(text);
                if (shown) {
                    const r = window.get_frame_rect();
                    show.frames.push({
                        monitor: monitorOf(view),
                        size: `${r.width}x${r.height}`,
                        rect: `${kind} ${r.x},${r.y} ${r.width}x${r.height}`,
                        opaque: item.get_paint_opacity() === 255,
                    });
                }
            }
        }
    });
    const last = () => [...shows.values()].pop();
    globalThis.pyttyFrames = target => {
        const show = last();
        if (!show || ms() - show.mapped < 1000)
            return 'pending';
        const count = new Map();
        for (const f of show.frames)
            count.set(f.monitor, (count.get(f.monitor) ?? 0) + 1);
        const wrong = show.frames.filter(f => f.monitor !== target).length;
        const sizes = [...new Set(show.frames.map(f => f.size))];
        const animated = show.frames.some(f => !f.opaque) ? 'yes' : 'no';
        return `shown=${show.frames.length} wrong=${wrong} ` +
            `monitors=${[...count].map(([m, n]) => `${m}:${n}`).join(',')} sizes=${sizes.join(',')} ` +
            `map=${show.size} animated=${animated}`;
    };
    // pyttyFramesAt('<x>,<y> <w>x<h>'): "ok shown=<frames>" when each frame that showed the
    // newest window showed its actor with this frame rectangle (stage pixels), else
    // "FAIL shown=<frames> off=<other frames> first=<actor|clone> <rect>"; or "pending".
    globalThis.pyttyFramesAt = want => {
        const show = last();
        if (!show || ms() - show.mapped < 1000)
            return 'pending';
        const off = show.frames.filter(f => f.rect !== `actor ${want}`);
        const shown = show.frames.length;
        return off.length || !shown
            ? `FAIL shown=${shown} off=${off.length} first=${off[0]?.rect ?? 'none'}`
            : `ok shown=${shown}`;
    };
    // pyttyFramesFinal(): pyttyFramesAt with the frame rectangle that the newest window has
    // now, its final place.
    globalThis.pyttyFramesFinal = () => {
        const r = [...shows.keys()].pop()?.get_frame_rect();
        return r ? globalThis.pyttyFramesAt(`${r.x},${r.y} ${r.width}x${r.height}`) : 'pending';
    };
    globalThis.pyttyFrameLog = () => last()?.log.join(' | ') ?? 'none';
}

// For Eval: pyttyWatchEffects() records GNOME's animations of pytty windows from now on, and
// pyttyEffects() reads the last show and hide (docker/quick-frame.sh --effects). It connects
// after GNOME's window manager and after the extensions, so it sees what they did: GNOME's
// open animation starts with opacity 0 and a small scale, and its close animation keeps the
// window on the screen for 150 ms or more after the window goes.
function watchEffects() {
    if (globalThis.pyttyEffects)
        return;
    let map = 'none', close = 'none';
    const look = actor => {
        const r = actor.meta_window.get_frame_rect();
        return `opacity=${actor.opacity} scale=${actor.scale_x}x${actor.scale_y} ` +
            `${r.x},${r.y} ${r.width}x${r.height}`;
    };
    global.window_manager.connect('map', (_wm, actor) => {
        const window = actor.meta_window;
        if (window?.get_gtk_application_id() !== 'com.perkelelabs.PyTTY' ||
            window.get_title() === 'Preferences')
            return;
        const animated = actor.opacity < 255 || actor.scale_x < 1 ? 'animated' : 'instant';
        map = `${animated} map: ${look(actor)}`;
        close = 'none';
        const painted = global.stage.connect('after-paint', () => {
            global.stage.disconnect(painted);
            map += `; first frame: ${look(actor)}`;
        });
        const unmanaging = window.connect('unmanaging', () => {
            window.disconnect(unmanaging);
            const start = GLib.get_monotonic_time();
            actor.connect('destroy', () => {
                const ms = Math.round((GLib.get_monotonic_time() - start) / 1000);
                close = `${ms < 50 ? 'instant' : 'animated'} (${ms} ms)`;
            });
        });
    });
    globalThis.pyttyEffects = () => `map=${map} close=${close}`;
}

// The shell runs this after its start and quits when it ends.
export async function run() {
    await new Promise(() => {});
}
