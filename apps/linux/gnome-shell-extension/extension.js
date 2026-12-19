// PyTTY Terminal Extensions: puts each terminal window of the pytty terminal on its screen,
// at its place and with its size, and a restored window on its workspace, minimized and in
// its order, as pytty gives them (windows.js); keeps the workspaces of the terminal windows
// while pytty restarts (Restarting); and puts the hotkey window
// where pytty's preferences say ([hotkey] position, screen, height, width, all_workspaces),
// with animation_ms = 0 shown and hidden with no animation. GNOME places every new window
// itself, and an application cannot move its own window on Wayland.
//
// pytty serves the object /com/perkelelabs/PyTTY/ShellExtension on its bus name com.perkelelabs.PyTTY
// (docs/linux.md, "GNOME Shell extension"), contract 3. The extension tells pytty the
// screens, reads the hotkey window and the terminal windows with their targets from it, and
// reports where each terminal window is. It accepts a window only when its GTK application
// id, window object path and unique bus name are the ones of that pytty. It never starts
// pytty and has no settings of its own.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Config from 'resource:///org/gnome/shell/misc/config.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

import {hotkeyFrame, visorDecision, visorOffscreenY, visorRemainingMs} from './frame.js';
import {Windows, maximizedAny, plain, unmaximize, willMaximize} from './windows.js';

const BUS_NAME = 'com.perkelelabs.PyTTY';
const OBJECT_PATH = '/com/perkelelabs/PyTTY/ShellExtension';
const INTERFACE = 'com.perkelelabs.PyTTY.ShellExtension';
// The `Version` of the D-Bus contract that this extension understands.
const CONTRACT = 3;
// The version of this extension, which pytty compares with its own copy.
const VERSION = 6;

// The longest time that a hotkey window stays invisible while it goes to its screen; pytty's
// answer to a new size usually takes about 0.1 s.
const HIDDEN_MAX_MS = 500;
// The longest wait for the state of the monitors; the reports wait for it. A busy GNOME
// Shell (at the start) answers late: the extension asks again, at most 3 times.
const STATE_TIMEOUT_MS = 1000;
const STATE_TRIES = 3;

/** One connection to pytty: from enable() to disable(), for each owner of the bus name. */
class Link {
    constructor(log, visor) {
        this._log = log;
        this._visor = visor;
        this._owner = null;
        this._cancellable = null;
        this._subscription = 0;
        this._greeting = false;
        this._greeted = false;
        // pytty has contract 3: it reads the messages of this extension.
        this.understood = false;
        // Windows of pytty that wait for their object path or a list: MetaWindow ->
        // {ids: signal ids, mapped: GNOME showed it}.
        this._pending = new Map();
        this.screens = new Screens(this);
        this.hotkey = new Hotkey(this);
        this.windows = new Windows(this);

        this._watch = Gio.bus_watch_name(Gio.BusType.SESSION, BUS_NAME,
            Gio.BusNameWatcherFlags.NONE,
            (_connection, _name, owner) => this.guard(() => this._appeared(owner)),
            () => this.guard(() => this._vanished()));
        const display = global.display;
        this._signals = [
            [display, display.connect('window-created',
                (_display, window) => this.guard(() => this.examine(window)))],
            [display, display.connect('workareas-changed', () => this.guard(() => {
                this.screens.settle();
                this.hotkey.place();
            }))],
            [display, display.connect('grab-op-begin',
                (_display, window) => this.guard(() => this.windows.grab(window, true)))],
            [display, display.connect('grab-op-end',
                (_display, window) => this.guard(() => this.windows.grab(window, false)))],
            [global.window_manager, global.window_manager.connect('map',
                (_wm, actor) => this.guard(() => this._mapped(actor)))],
            [global.window_manager, global.window_manager.connect('size-change',
                (_wm, actor) => this.guard(() => {
                    this.windows.effect(actor);
                    this.hotkey.effect(actor);
                }))],
            [Main.layoutManager, Main.layoutManager.connect('monitors-changed',
                () => this.guard(() => this.screens.settle()))],
            // A workspace that comes or goes changes the numbers of the later ones.
            ...['workspace-added', 'workspace-removed', 'workspaces-reordered'].map(signal =>
                [global.workspace_manager, global.workspace_manager.connect(signal,
                    () => this.guard(() => this.windows.renumbered()))]),
        ];
        this.screens.settle();
        // The windows that are there already (the lock screen ended, or turned on).
        for (const actor of global.get_window_actors()) {
            const window = actor.meta_window;
            this.examine(window, window.get_frame_rect().width > 0);
        }
    }

    destroy() {
        if (this._owner)
            this.call('Goodbye', null);
        this._vanished();
        Gio.bus_unwatch_name(this._watch);
        for (const [object, id] of this._signals)
            object.disconnect(id);
        this.screens.destroy();
        for (const window of [...this._pending.keys()])
            this._forget(window);
        this.hotkey.release();
    }

    /**
     * Runs a handler of a signal, a reply or a source; an error goes to the log, never
     * further. A cancelled call (pytty left, or disable()) is no error.
     */
    guard(handler) {
        try {
            handler();
        } catch (e) {
            if (!e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                this._log(e);
        }
    }

    log(e) {
        this._log(e);
    }

    /**
     * pytty runs. It serves the object only where it needs the extension (GNOME on
     * Wayland); elsewhere, as on GNOME on X11, the extension stays idle and silent. An
     * extension that asked before the object was there greets at the first signal.
     */
    _appeared(owner) {
        this._vanished();
        this._owner = owner;
        this._cancellable = new Gio.Cancellable();
        this._subscription = Gio.DBus.session.signal_subscribe(owner, INTERFACE, null,
            OBJECT_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _sender, _path, _iface, signal, parameters) => this.guard(() => {
                if (!this._greeted)
                    this._greet();
                else if (this.understood && signal === 'HotkeyChanged')
                    this._hotkeyChanged(parameters.recursiveUnpack()[0]);
                else if (this.understood && signal === 'WindowsChanged')
                    this._fetchWindows();
                else if (this.understood && signal === 'Restarting')
                    this.windows.keepWorkspaces();
            }));
        this._greet();
    }

    /** Reads the contract version, says Hello, sends the screens, reads the windows. */
    _greet() {
        if (this._greeting)
            return;
        this._greeting = true;
        Gio.DBus.session.call(this._owner, OBJECT_PATH, 'org.freedesktop.DBus.Properties', 'Get',
            new GLib.Variant('(ss)', [INTERFACE, 'Version']), new GLib.VariantType('(v)'),
            Gio.DBusCallFlags.NO_AUTO_START, -1, this._cancellable,
            (connection, result) => this.guard(() => {
                this._greeting = false;
                let version;
                try {
                    [version] = connection.call_finish(result).deepUnpack();
                } catch (e) {
                    if (Gio.DBusError.is_remote_error(e))
                        return;
                    throw e;
                }
                this._greeted = true;
                // pytty offers an update when this extension is older than its copy.
                this.call('Hello', new GLib.Variant('(a{sv})', [{
                    version: new GLib.Variant('u', VERSION),
                    contract: new GLib.Variant('u', CONTRACT),
                    shell: new GLib.Variant('s', Config.PACKAGE_VERSION),
                }]));
                this.understood = version.unpack() === CONTRACT;
                if (!this.understood)
                    return;
                this.screens.send();
                Gio.DBus.session.call(this._owner, OBJECT_PATH, INTERFACE, 'GetHotkey', null,
                    new GLib.VariantType('(a{sv})'), Gio.DBusCallFlags.NO_AUTO_START, -1,
                    this._cancellable,
                    (bus, reply) => this.guard(() =>
                        this._hotkeyChanged(bus.call_finish(reply).recursiveUnpack()[0])));
                this._fetchWindows();
            }));
    }

    /** One call for each signal: the replies come in order, and the last one wins. */
    _fetchWindows() {
        Gio.DBus.session.call(this._owner, OBJECT_PATH, INTERFACE, 'GetWindows', null,
            new GLib.VariantType('(uaa{sv})'), Gio.DBusCallFlags.NO_AUTO_START, -1,
            this._cancellable,
            (connection, result) => this.guard(() => {
                const [serial, windows] = connection.call_finish(result).recursiveUnpack();
                this.windows.apply(serial, windows);
            }));
    }

    _vanished() {
        this._cancellable?.cancel();
        this._cancellable = null;
        if (this._subscription)
            Gio.DBus.session.signal_unsubscribe(this._subscription);
        this._subscription = 0;
        this._owner = null;
        this._greeting = false;
        this._greeted = false;
        this.understood = false;
        this.hotkey.setPlacement(null);
        this.windows.destroy();
    }

    /**
     * A method call to pytty without a reply (each one succeeds in pytty): the message has
     * the flag "no reply expected", so a pytty that just left writes no line in the log.
     */
    call(method, parameters) {
        if (!this._owner)
            return;
        Gio.DBus.session.call(this._owner, OBJECT_PATH, INTERFACE, method, parameters, null,
            Gio.DBusCallFlags.NO_AUTO_START, -1, null, null);
    }

    _hotkeyChanged(placement) {
        if (!this._owner)
            return;
        this._visor?.configure(placement);
        this.hotkey.setPlacement(placement);
        this.examinePending();
        const window = this.hotkey.window;
        if (window && this._kind(window) !== 'hotkey')
            this.hotkey.release();
        this.hotkey.place();
    }

    /** The state of the monitors is read (or the read failed): the reports can go. */
    settled(read) {
        if (read)
            this.screens.send();
        this.windows.flush();
        this.hotkey.place();
    }

    examinePending() {
        for (const [window, {mapped}] of [...this._pending])
            this.examine(window, mapped);
    }

    /**
     * A new window, one whose GTK properties came later, or one that the last list of
     * pytty has now. `mapped`: GNOME showed it already.
     */
    examine(window, mapped = false) {
        const kind = this._kind(window);
        if (kind) {
            mapped ||= this._pending.get(window)?.mapped ?? false;
            this._forget(window);
            if (kind === 'hotkey')
                this.hotkey.adopt(window, mapped);
            else if (!this.windows.has(window))
                this.windows.adopt(window, mapped);
            return;
        }
        const appId = window.get_gtk_application_id();
        if ((appId === null || appId === BUS_NAME) && !this._pending.has(window) &&
            window !== this.hotkey.window && !this.windows.has(window)) {
            // GTK sends the D-Bus properties just after the window exists.
            this._pending.set(window, {
                mapped,
                ids: [
                    window.connect('notify::gtk-window-object-path',
                        () => this.guard(() => this.examine(window))),
                    window.connect('unmanaged', () => this.guard(() => this._forget(window))),
                ],
            });
        }
    }

    _forget(window) {
        for (const id of this._pending.get(window)?.ids ?? [])
            window.disconnect(id);
        this._pending.delete(window);
    }

    /**
     * 'hotkey' or 'terminal' for a window of the pytty that owns the name, with the path of
     * the hotkey window or a path of the last list of terminal windows; else null. Each
     * other window of pytty (Preferences, a dialog) is never touched.
     */
    _kind(window) {
        if (!this.understood || window.get_gtk_application_id() !== BUS_NAME ||
            window.get_gtk_unique_bus_name() !== this._owner)
            return null;
        const path = window.get_gtk_window_object_path();
        if (path && path === this.hotkey.path)
            return 'hotkey';
        return path && this.windows.listed(path) ? 'terminal' : null;
    }

    _mapped(actor) {
        const pending = this._pending.get(actor.meta_window);
        if (pending)
            pending.mapped = true;
        this.hotkey.mapped(actor);
        this.windows.mapped(actor);
        this._visor?.onMapped(actor);
    }
}

/**
 * The monitors: their state from Mutter's DisplayConfig, the list for `Screens`, and the
 * conversions between the stage and the logical pixels of a monitor. While the state is
 * read after a change of the monitors or of a work area, the reports wait (`held`), so
 * pytty gets the new list before them.
 */
class Screens {
    constructor(link) {
        this._link = link;
        // Mutter lays out the monitors in physical pixels (no fractional scaling).
        this.physical = false;
        this.held = false;
        this._list = null;
        this._connectors = new Map();
        this._generation = 0;
        this._cancellable = null;
    }

    destroy() {
        this._cancellable?.cancel();
    }

    /**
     * Holds the reports and reads the state of the monitors again (the layout mode, the
     * connectors). A new change before the answer starts again.
     */
    settle(tries = 1) {
        this.held = true;
        const generation = ++this._generation;
        this._cancellable?.cancel();
        this._cancellable = new Gio.Cancellable();
        Gio.DBus.session.call('org.gnome.Mutter.DisplayConfig', '/org/gnome/Mutter/DisplayConfig',
            'org.gnome.Mutter.DisplayConfig', 'GetCurrentState', null, null,
            Gio.DBusCallFlags.NO_AUTO_START, STATE_TIMEOUT_MS, this._cancellable,
            (connection, result) => this._link.guard(() => {
                if (generation !== this._generation)
                    return;
                let read = true;
                try {
                    this._read(connection.call_finish(result));
                } catch (e) {
                    if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.TIMED_OUT) &&
                        tries < STATE_TRIES) {
                        this.settle(tries + 1);
                        return;
                    }
                    // No Screens: pytty keeps its list. The reports go.
                    this._link.log(e);
                    read = false;
                }
                this.held = false;
                this._link.settled(read);
            }));
    }

    /** The answer of GetCurrentState: the layout mode, and one screen per logical monitor. */
    _read(reply) {
        const [, , logical, properties] = reply.deepUnpack();
        this.physical = properties['layout-mode']?.unpack() === 2;
        const manager = global.backend.get_monitor_manager();
        this._connectors = new Map();
        this._list = [];
        for (const [x, y, scale, , primary, monitors] of logical) {
            const [connector, vendor, product, serial] = monitors[0];
            const index = manager.get_monitor_for_connector(connector);
            if (index < 0)
                continue;
            // Mirrored monitors: the first connector names the screen.
            if (!this._connectors.has(index))
                this._connectors.set(index, connector);
            const g = global.display.get_monitor_geometry(index);
            const f = this.factor(index);
            this._list.push({connector, vendor, product, serial, x, y, width: g.width / f,
                height: g.height / f, scale, primary});
        }
    }

    /** Sends `Screens` to pytty, when the state is read and pytty reads it. */
    send() {
        if (!this._list || this.held || !this._link.understood)
            return;
        const v = (type, value) => new GLib.Variant(type, value);
        this._link.call('Screens', v('(aa{sv})', [this._list.map(s => ({
            connector: v('s', s.connector), vendor: v('s', s.vendor),
            product: v('s', s.product), serial: v('s', s.serial),
            x: v('d', s.x), y: v('d', s.y), width: v('d', s.width), height: v('d', s.height),
            scale: v('d', s.scale), primary: v('b', s.primary),
        }))]));
    }

    /** The Mutter monitor of a connector, or -1: the only map from one to the other. */
    index(connector) {
        return global.backend.get_monitor_manager().get_monitor_for_connector(connector);
    }

    /** The connector of a Mutter monitor, from the last read; null when unknown. */
    connector(index) {
        return this._connectors.get(index) ?? null;
    }

    /** Stage pixels per logical pixel on a monitor. */
    factor(index) {
        return this.physical ? global.display.get_monitor_scale(index) : 1;
    }

    /** A rectangle in logical pixels from the corner of a monitor, in stage pixels. */
    toStage(index, rect) {
        const g = global.display.get_monitor_geometry(index);
        const f = this.factor(index);
        return {x: g.x + Math.round(rect.x * f), y: g.y + Math.round(rect.y * f),
            width: Math.round(rect.width * f), height: Math.round(rect.height * f)};
    }

    /** A rectangle of the stage in logical pixels from the corner of a monitor. */
    toLogical(index, rect) {
        const g = global.display.get_monitor_geometry(index);
        const f = this.factor(index);
        return {x: (rect.x - g.x) / f, y: (rect.y - g.y) / f,
            width: rect.width / f, height: rect.height / f};
    }

    /** The work area of a monitor for a window, in logical pixels from its corner. */
    workLogical(index, window) {
        return this.toLogical(index, window.get_work_area_for_monitor(index));
    }
}

/** The hotkey window of pytty: where [hotkey] says, above the other windows. */
class Hotkey {
    constructor(link) {
        this._link = link;
        this._placement = null;
        this.window = null;
        this._windowSignals = [];
        // GNOME showed the window (map), the monitor of its frame, and whether the extension
        // keeps it invisible until it is on that monitor (_hideUntilPlaced).
        this._shown = false;
        this._target = -1;
        // The frame that place() asked for; a hidden window shows when it has its size.
        this._goal = null;
        this._hidden = false;
        this._hiddenTimeout = 0;
    }

    /** The object path of the hotkey window, or null. */
    get path() {
        return this._placement?.window || null;
    }

    setPlacement(placement) {
        this._placement = placement;
        if (!placement)
            this.release();
    }

    /**
     * The hotkey window: size it now, so that its first frame has the right size. `mapped`:
     * GNOME showed it already.
     */
    adopt(window, mapped = false) {
        this.release();
        this.window = window;
        this._shown = false;
        const guard = handler => () => this._link.guard(handler);
        this._windowSignals = [
            window.connect('unmanaged', guard(() => this.release())),
            // Leaving full screen restores the frame from before: place it again. The change
            // of full screen used up a skipped effect (GNOME's size change animation).
            window.connect('notify::fullscreen', guard(() => {
                this.place();
                this._skipEffect();
            })),
            // The window goes (pytty hides it): just before GNOME's close animation, which
            // then owns the actor.
            window.connect('unmanaging', guard(() => {
                this._hidden = false;
                this._skipEffect();
            })),
            // Before GNOME shows the window, its first buffer gives it its size. After that,
            // a new size or place can put a hidden window on its monitor.
            window.connect('size-changed', guard(() => {
                if (this._shown)
                    this._showWhenPlaced();
                else
                    this._hideUntilPlaced();
            })),
            window.connect('position-changed', guard(() => this._showWhenPlaced())),
            // GNOME maximizes a new window that covers most of the work area of the screen
            // where it opens, before the map or after it (GNOME 49 and 50: in an idle
            // source). place() undoes that.
            window.connect('notify::maximized-horizontally', guard(() => this._maximizeChanged())),
            window.connect('notify::maximized-vertically', guard(() => this._maximizeChanged())),
        ];
        // At its first show pytty can name the window after its first buffer.
        if (!mapped && window.get_frame_rect().width > 0)
            this._hideUntilPlaced();
        this.place();
        this._skipEffect();
    }

    /**
     * Before GNOME shows the window: when Mutter cannot put it fully on its screen at once,
     * the window stays invisible until it is there (mapped, _showWhenPlaced), and GNOME
     * skips its open animation for this show. Mutter moves a window at once only when its
     * size stays (a new size waits for pytty's answer), so this is for a window larger than
     * the work area of its screen, and for a window that GNOME maximizes on the screen
     * where it opens (pytty sized it for a larger screen). A full-screen window is on its
     * screen from its first buffer: Mutter does not place it, and place() chose its monitor
     * before.
     */
    _hideUntilPlaced() {
        const window = this.window;
        if (this._placement.position === 'fullscreen' || window.is_fullscreen())
            return;
        const size = window.get_frame_rect();
        const work = window.get_work_area_for_monitor(this._monitor());
        const larger = size.width > work.width || size.height > work.height;
        if (larger || willMaximize(size, window.get_work_area_current_monitor()))
            this._hide();
    }

    _hide() {
        const actor = this.window.get_compositor_private();
        if (actor) {
            this._hidden = true;
            Main.wm.skipNextEffect(actor);
        }
    }

    /** Shows the hidden window when it has its frame, on its monitor. */
    _showWhenPlaced() {
        if (!this._hidden || !this._shown || maximizedAny(this.window))
            return;
        const frame = this.window.get_frame_rect();
        if (this._goal && (frame.width !== this._goal.width ||
            frame.height !== this._goal.height))
            return;
        const screen = global.display.get_monitor_geometry(this._target);
        if (frame.x >= screen.x && frame.y >= screen.y &&
            frame.x + frame.width <= screen.x + screen.width &&
            frame.y + frame.height <= screen.y + screen.height)
            this._show();
    }

    /** Ends the time of a hidden window: it shows now. */
    _show() {
        if (this._hiddenTimeout)
            GLib.source_remove(this._hiddenTimeout);
        this._hiddenTimeout = 0;
        const actor = this.window?.get_compositor_private();
        if (this._hidden && actor)
            actor.opacity = 255;
        this._hidden = false;
    }

    /**
     * GNOME maximized the window: give it its frame. Before the map, the window stays
     * invisible until it has its frame.
     */
    _maximizeChanged() {
        if (!maximizedAny(this.window))
            return;
        if (!this._shown && this._placement.position !== 'fullscreen')
            this._hide();
        this.place();
    }

    /**
     * A size change of GNOME (a maximize, or its undo) uses up the skipped effect. Before the
     * map, skip again for the open animation of a hidden window, or of `animation_ms` 0.
     * While a shown window is hidden, skip again for the next size change: an undo of a
     * maximize that Mutter takes only after the map is two of them (the state, then the move
     * to the target monitor).
     */
    effect(actor) {
        if (actor.meta_window === this.window && (this._hidden ||
            (!this._shown && this._placement?.animation_ms === 0)))
            Main.wm.skipNextEffect(actor);
    }

    /**
     * With `animation_ms` 0 the window shows and hides at once: GNOME skips its next
     * animation of the window (the open animation after adopt, the close animation after
     * `unmanaging`). With more than 0, GNOME's own animations play.
     */
    _skipEffect() {
        const actor = this.window?.get_compositor_private();
        if (actor && this._placement?.animation_ms === 0)
            Main.wm.skipNextEffect(actor);
    }

    release() {
        this._show();
        for (const id of this._windowSignals)
            this.window?.disconnect(id);
        this._windowSignals = [];
        this.window = null;
    }

    /** The monitor of [hotkey] screen. */
    _monitor() {
        const display = global.display;
        switch (this._placement.screen) {
        case 'primary':
            return display.get_primary_monitor();
        case 'focused': {
            const focus = display.focus_window;
            return focus && focus !== this.window ? focus.get_monitor()
                : this.window.get_monitor();
        }
        default:
            return display.get_current_monitor();
        }
    }

    /** Puts the hotkey window at its frame, above other windows. */
    place() {
        const window = this.window;
        const placement = this._placement;
        if (!window || !placement)
            return;
        const monitor = this._monitor();
        this._target = monitor;
        if (placement.all_workspaces)
            window.stick();
        else
            window.unstick();
        window.make_above();
        // In full screen pytty asks for the state; the extension chooses the monitor.
        if (placement.position === 'fullscreen' || window.is_fullscreen()) {
            this._goal = null;
            if (window.get_monitor() !== monitor)
                window.move_to_monitor(monitor);
            return;
        }
        // The frame of [hotkey] replaces a maximize of GNOME, with no size change animation
        // of a window that shows.
        if (maximizedAny(window)) {
            const actor = window.get_compositor_private();
            if (actor && this._shown)
                Main.wm.skipNextEffect(actor);
            unmaximize(window);
        }
        // pytty gives rows and columns in logical pixels. In the physical layout one of them
        // is `scale` pixels of the stage.
        const scale = this._link.screens.factor(monitor);
        const stage = size => 'pixels' in size ? {pixels: size.pixels * scale} : size;
        const frame = hotkeyFrame(placement.position, stage(placement.height),
            stage(placement.width), plain(window.get_work_area_for_monitor(monitor)),
            plain(global.display.get_monitor_geometry(monitor)));
        this._goal = frame;
        // First a move that keeps the size, into the work area: Mutter does it at once, also
        // to another monitor, and GNOME animates nothing (move_to_monitor starts GNOME's size
        // change animation, which shows the window on the old monitor). The new size waits
        // for pytty's answer (one round trip); Mutter keeps the place until then.
        const work = window.get_work_area_for_monitor(monitor);
        const now = window.get_frame_rect();
        window.move_frame(false,
            Math.max(work.x, Math.min(frame.x, work.x + work.width - now.width)),
            Math.max(work.y, Math.min(frame.y, work.y + work.height - now.height)));
        window.move_resize_frame(false, frame.x, frame.y, frame.width, frame.height);
    }

    /**
     * The window shows: put it in place and give it the focus. There is no slide: GNOME's
     * own open animation ends with a reset of the window's transforms (windowManager.js,
     * _mapWindowDone), which would cut a slide short.
     */
    mapped(actor) {
        const window = actor.meta_window;
        if (!window || window !== this.window)
            return;
        this._shown = true;
        if (this._hidden) {
            actor.opacity = 0;
            // The open animation used the skipped effect. A size change of GNOME after the
            // map (GNOME 49 and 50 maximize in an idle source) is not animated either; when
            // none comes, the close animation of this show uses the skip.
            Main.wm.skipNextEffect(actor);
            this._hiddenTimeout = GLib.timeout_add(GLib.PRIORITY_DEFAULT, HIDDEN_MAX_MS, () => {
                this._hiddenTimeout = 0;
                this._link.guard(() => this._show());
                return GLib.SOURCE_REMOVE;
            });
        }
        this.place();
        this._showWhenPlaced();
        Main.activateWindow(window);
    }
}

/**
 * Quake visor for the main PyTTY window(s): pressing the shortcut (default `section`, §)
 * drops PyTTY down from the top edge of the monitor, and pressing it again slides it quickly
 * back up and hides (minimizes) it. No separate visor window is created.
 */
class Visor {
    constructor(log) {
        this._log = log;
        this._link = null;
        this._enabled = true;
        this._shortcut = 'section';
        this._showMs = 150;
        this._hideMs = 100;
        this._action = Meta.KeyBindingAction.NONE;
        this._phase = 'idle';
        this._animWindow = null;
        this._pendingDrop = false;
        this._pendingTimeout = 0;
        this._signalId = global.display.connect('accelerator-activated',
            (_display, action, _device, timestamp) => this._guard(() => {
                if (this._action !== Meta.KeyBindingAction.NONE && action === this._action)
                    this.toggle(timestamp);
            }));
        this._grab();
    }

    setLink(link) {
        this._link = link;
    }

    _guard(handler) {
        try {
            handler();
        } catch (e) {
            this._log(e);
        }
    }

    configure(placement) {
        if (!placement)
            return;
        const enabled = 'visor_enabled' in placement ? Boolean(placement.visor_enabled) : this._enabled;
        const shortcut = 'visor_shortcut' in placement ? String(placement.visor_shortcut ?? '') : this._shortcut;
        const showMs = 'visor_show_ms' in placement ? Number(placement.visor_show_ms) : this._showMs;
        const hideMs = 'visor_hide_ms' in placement ? Number(placement.visor_hide_ms) : this._hideMs;
        const regrab = enabled !== this._enabled || shortcut !== this._shortcut;
        this._enabled = enabled;
        this._shortcut = shortcut;
        if (Number.isFinite(showMs) && showMs >= 0)
            this._showMs = showMs;
        if (Number.isFinite(hideMs) && hideMs >= 0)
            this._hideMs = hideMs;
        if (regrab)
            this._grab();
    }

    _ungrab() {
        if (this._action === Meta.KeyBindingAction.NONE)
            return;
        global.display.ungrab_accelerator(this._action);
        Main.wm.allowKeybinding(Meta.external_binding_name_for_action(this._action),
            Shell.ActionMode.NONE);
        this._action = Meta.KeyBindingAction.NONE;
    }

    _grab() {
        this._ungrab();
        if (!this._enabled || !this._shortcut)
            return;
        const action = global.display.grab_accelerator(this._shortcut,
            Meta.KeyBindingFlags.IGNORE_AUTOREPEAT);
        if (action === Meta.KeyBindingAction.NONE) {
            console.warn(`PyTTY Visor: cannot grab accelerator ${this._shortcut}`);
            return;
        }
        Main.wm.allowKeybinding(Meta.external_binding_name_for_action(action),
            Shell.ActionMode.NORMAL);
        this._action = action;
    }

    _isCandidate(window) {
        if (!window)
            return false;
        return window.get_gtk_application_id() === BUS_NAME &&
            window.get_window_type() === Meta.WindowType.NORMAL &&
            !window.is_skip_taskbar() &&
            window !== this._link?.hotkey?.window;
    }

    _candidateWindows() {
        return global.get_window_actors()
            .map(actor => actor.meta_window)
            .filter(window => this._isCandidate(window));
    }

    _clearPending() {
        this._pendingDrop = false;
        if (this._pendingTimeout) {
            GLib.source_remove(this._pendingTimeout);
            this._pendingTimeout = 0;
        }
    }

    toggle(timestamp) {
        const activeWs = global.workspace_manager.get_active_workspace();
        const focusedId = global.display.focus_window?.get_id() ?? null;
        const candidates = this._candidateWindows();
        const decision = visorDecision({
            windows: candidates.map(window => ({
                id: window.get_id(),
                minimized: window.minimized,
                onActiveWorkspace: window.located_on_workspace(activeWs),
                userTime: window.get_user_time(),
            })),
            focusedId,
            phase: this._phase,
        });
        if (decision.action === 'launch') {
            this._clearPending();
            this._pendingDrop = true;
            this._pendingTimeout = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 5000, () => {
                this._pendingTimeout = 0;
                this._pendingDrop = false;
                return GLib.SOURCE_REMOVE;
            });
            const app = Shell.AppSystem.get_default().lookup_app(`${BUS_NAME}.desktop`);
            if (app)
                app.activate();
            return;
        }
        const window = candidates.find(w => w.get_id() === decision.id);
        if (!window)
            return;
        if (decision.action === 'hide')
            this._slideUp(window);
        else
            this._slideDown(window, timestamp, activeWs);
    }

    _slideDown(window, timestamp, activeWs) {
        const actor = window.get_compositor_private();
        if (activeWs && !window.located_on_workspace(activeWs))
            window.change_workspace(activeWs);
        const curMon = global.display.get_current_monitor();
        if (curMon >= 0 && window.get_monitor() !== curMon) {
            if (actor)
                Main.wm.skipNextEffect(actor);
            window.move_to_monitor(curMon);
        }
        if (window.minimized) {
            if (actor)
                Main.wm.skipNextEffect(actor);
            window.unminimize();
        }
        window.raise();
        Main.activateWindow(window, timestamp);
        if (!actor || this._showMs <= 0) {
            if (actor) {
                actor.remove_all_transitions();
                actor.translation_y = 0;
            }
            this._phase = 'idle';
            this._animWindow = null;
            return;
        }
        const monitor = window.get_monitor();
        const offY = visorOffscreenY(plain(window.get_frame_rect()),
            plain(global.display.get_monitor_geometry(monitor)));
        const startY = (this._phase === 'hiding' || this._phase === 'showing') &&
            this._animWindow === window ? actor.translation_y : offY;
        const duration = visorRemainingMs(startY, 0, Math.abs(offY), this._showMs);
        actor.remove_all_transitions();
        if (duration <= 0) {
            actor.translation_y = 0;
            this._phase = 'idle';
            this._animWindow = null;
            return;
        }
        actor.translation_y = startY;
        this._phase = 'showing';
        this._animWindow = window;
        actor.ease({
            translation_y: 0,
            duration,
            mode: Clutter.AnimationMode.EASE_OUT_CUBIC,
            onStopped: finished => {
                if (finished && this._animWindow === window) {
                    actor.translation_y = 0;
                    this._phase = 'idle';
                    this._animWindow = null;
                }
            },
        });
    }

    _slideUp(window) {
        const actor = window.get_compositor_private();
        if (!actor || this._hideMs <= 0) {
            if (actor) {
                Main.wm.skipNextEffect(actor);
                actor.remove_all_transitions();
                actor.translation_y = 0;
            }
            window.minimize();
            this._phase = 'idle';
            this._animWindow = null;
            return;
        }
        const monitor = window.get_monitor();
        const offY = visorOffscreenY(plain(window.get_frame_rect()),
            plain(global.display.get_monitor_geometry(monitor)));
        const startY = (this._phase === 'showing' || this._phase === 'hiding') &&
            this._animWindow === window ? actor.translation_y : 0;
        const duration = visorRemainingMs(startY, offY, Math.abs(offY), this._hideMs);
        actor.remove_all_transitions();
        if (duration <= 0) {
            Main.wm.skipNextEffect(actor);
            window.minimize();
            actor.translation_y = 0;
            this._phase = 'idle';
            this._animWindow = null;
            return;
        }
        actor.translation_y = startY;
        this._phase = 'hiding';
        this._animWindow = window;
        actor.ease({
            translation_y: offY,
            duration,
            mode: Clutter.AnimationMode.EASE_IN_QUAD,
            onStopped: finished => {
                if (finished && this._animWindow === window) {
                    Main.wm.skipNextEffect(actor);
                    window.minimize();
                    actor.translation_y = 0;
                    this._phase = 'idle';
                    this._animWindow = null;
                }
            },
        });
    }

    onMapped(actor) {
        if (!this._pendingDrop)
            return;
        const window = actor.meta_window;
        if (!this._isCandidate(window))
            return;
        this._clearPending();
        this._slideDown(window, global.get_current_time(),
            global.workspace_manager.get_active_workspace());
    }

    destroy() {
        this._clearPending();
        this._ungrab();
        if (this._signalId) {
            global.display.disconnect(this._signalId);
            this._signalId = 0;
        }
        const actor = this._animWindow?.get_compositor_private();
        if (actor) {
            actor.remove_all_transitions();
            actor.translation_y = 0;
        }
        this._animWindow = null;
        this._phase = 'idle';
        this._link = null;
    }
}

export default class PyTTYTerminalExtensions extends Extension {
    enable() {
        const log = e => console.error(`${this.uuid}:`, e);
        this._visor = new Visor(log);
        this._link = new Link(log, this._visor);
        this._visor.setLink(this._link);
    }

    disable() {
        this._link?.destroy();
        this._link = null;
        this._visor?.destroy();
        this._visor = null;
    }
}
