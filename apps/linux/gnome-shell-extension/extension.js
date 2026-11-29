// kukka Hotkey Window: puts the hotkey window of the kukka terminal where kukka's
// preferences say ([hotkey] position, screen, height, width, all_workspaces), and with
// animation_ms = 0 shows and hides it with no animation. GNOME
// places every new window itself, and an application cannot move its own window on Wayland.
//
// kukka serves the object /dev/kukka/Kukka/QuickTerminal on its bus name dev.kukka.Kukka
// (docs/linux.md, "GNOME Shell extension"). The extension reads the placement from it, and
// accepts a window only when its GTK application id, window object path and unique bus name
// are the ones of that kukka. It never starts kukka and has no settings of its own.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Config from 'resource:///org/gnome/shell/misc/config.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

import {hotkeyFrame} from './frame.js';

const BUS_NAME = 'dev.kukka.Kukka';
const OBJECT_PATH = '/dev/kukka/Kukka/QuickTerminal';
const INTERFACE = 'dev.kukka.Kukka.QuickTerminal';
// The `Version` of the D-Bus contract that this extension understands.
const CONTRACT = 2;
// The version of this extension, which kukka compares with its own copy.
const VERSION = 2;

/** A rectangle of Mutter as a plain object. */
function plain(rect) {
    return {x: rect.x, y: rect.y, width: rect.width, height: rect.height};
}

// The longest time that a hotkey window stays invisible while it goes to its screen; kukka's
// answer to a new size usually takes about 0.1 s.
const HIDDEN_MAX_MS = 500;

/** One connection to kukka: from the time the bus name has an owner to disable(). */
class Placer {
    constructor(log) {
        this._log = log;
        this._owner = null;
        this._placement = null;
        this._cancellable = null;
        this._subscription = 0;
        this._greeting = false;
        this._greeted = false;
        this._understood = false;
        // Windows of kukka that wait for their object path: MetaWindow -> signal ids.
        this._pending = new Map();
        this._window = null;
        this._windowSignals = [];
        // The hotkey window: GNOME showed it (map), the monitor of its frame, and whether the
        // extension keeps it invisible until it is on that monitor (_hideUntilPlaced).
        this._shown = false;
        this._target = -1;
        this._hidden = false;
        this._hiddenTimeout = 0;
        // Mutter lays out the monitors in physical pixels (no fractional scaling).
        this._physical = false;
        this._layoutCancellable = new Gio.Cancellable();
        this._readLayout();

        this._watch = Gio.bus_watch_name(Gio.BusType.SESSION, BUS_NAME,
            Gio.BusNameWatcherFlags.NONE,
            (_connection, _name, owner) => this._guard(() => this._appeared(owner)),
            () => this._guard(() => this._vanished()));
        this._displaySignals = [
            global.display.connect('window-created',
                (_display, window) => this._guard(() => this._examine(window))),
            global.display.connect('workareas-changed', () => this._guard(() => this._place())),
        ];
        this._mapSignal = global.window_manager.connect('map',
            (_wm, actor) => this._guard(() => this._mapped(actor)));
        this._monitorsSignal = Main.layoutManager.connect('monitors-changed',
            () => this._guard(() => {
                this._readLayout();
                this._place();
            }));
        for (const actor of global.get_window_actors())
            this._examine(actor.meta_window);
    }

    destroy() {
        if (this._owner)
            this._call('Goodbye', null);
        this._vanished();
        Gio.bus_unwatch_name(this._watch);
        for (const id of this._displaySignals)
            global.display.disconnect(id);
        global.window_manager.disconnect(this._mapSignal);
        Main.layoutManager.disconnect(this._monitorsSignal);
        this._layoutCancellable.cancel();
        for (const window of [...this._pending.keys()])
            this._forget(window);
        this._release();
    }

    /**
     * Runs a handler of a signal or a reply; an error goes to the log, never further. A
     * cancelled call (kukka left, or disable()) is no error.
     */
    _guard(handler) {
        try {
            handler();
        } catch (e) {
            if (!e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                this._log(e);
        }
    }

    /**
     * kukka runs. It serves the object only where it needs the extension (GNOME on
     * Wayland); elsewhere, as on GNOME on X11, the extension stays idle and silent. kukka
     * owns its bus name a moment before it serves the object, and then sends
     * PlacementChanged once: the extension asks again on that signal.
     */
    _appeared(owner) {
        this._vanished();
        this._owner = owner;
        this._cancellable = new Gio.Cancellable();
        this._subscription = Gio.DBus.session.signal_subscribe(owner, INTERFACE,
            'PlacementChanged', OBJECT_PATH, null, Gio.DBusSignalFlags.NONE,
            (_c, _sender, _path, _iface, _signal, parameters) => this._guard(() => {
                if (!this._greeted)
                    this._greet();
                else if (this._understood)
                    this._update(parameters.recursiveUnpack()[0]);
            }));
        this._greet();
    }

    /** Reads the contract version, says Hello, and reads the placement. */
    _greet() {
        if (this._greeting)
            return;
        this._greeting = true;
        Gio.DBus.session.call(this._owner, OBJECT_PATH, 'org.freedesktop.DBus.Properties', 'Get',
            new GLib.Variant('(ss)', [INTERFACE, 'Version']), new GLib.VariantType('(v)'),
            Gio.DBusCallFlags.NO_AUTO_START, -1, this._cancellable,
            (connection, result) => this._guard(() => {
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
                // kukka offers an update when this extension is older than its copy.
                this._call('Hello', new GLib.Variant('(a{sv})', [{
                    version: new GLib.Variant('u', VERSION),
                    contract: new GLib.Variant('u', CONTRACT),
                    shell: new GLib.Variant('s', Config.PACKAGE_VERSION),
                }]));
                this._understood = version.unpack() === CONTRACT;
                if (this._understood)
                    this._fetch();
            }));
    }

    _fetch() {
        Gio.DBus.session.call(this._owner, OBJECT_PATH, INTERFACE, 'GetPlacement', null,
            new GLib.VariantType('(a{sv})'), Gio.DBusCallFlags.NO_AUTO_START, -1,
            this._cancellable,
            (connection, result) => this._guard(() => {
                const [placement] = connection.call_finish(result).recursiveUnpack();
                this._update(placement);
            }));
    }

    _vanished() {
        this._cancellable?.cancel();
        this._cancellable = null;
        if (this._subscription)
            Gio.DBus.session.signal_unsubscribe(this._subscription);
        this._subscription = 0;
        this._owner = null;
        this._placement = null;
        this._greeting = false;
        this._greeted = false;
        this._understood = false;
        this._release();
    }

    /** A method call to kukka without a reply value; errors go to the log. */
    _call(method, parameters) {
        Gio.DBus.session.call(this._owner, OBJECT_PATH, INTERFACE, method, parameters, null,
            Gio.DBusCallFlags.NO_AUTO_START, -1, null,
            (connection, result) => this._guard(() => connection.call_finish(result)));
    }

    _update(placement) {
        if (!this._owner)
            return;
        this._placement = placement;
        for (const window of [...this._pending.keys()])
            this._examine(window);
        if (this._window && !this._accepts(this._window))
            this._release();
        this._place();
    }

    /** A new window, or one whose GTK properties came later. */
    _examine(window) {
        const appId = window.get_gtk_application_id();
        if (this._accepts(window)) {
            this._forget(window);
            this._adopt(window);
        } else if ((appId === null || appId === BUS_NAME) && !this._pending.has(window) &&
                   window !== this._window) {
            // GTK sends the D-Bus properties just after the window exists.
            this._pending.set(window, [
                window.connect('notify::gtk-window-object-path',
                    () => this._guard(() => this._examine(window))),
                window.connect('unmanaged', () => this._guard(() => this._forget(window))),
            ]);
        }
    }

    _forget(window) {
        for (const id of this._pending.get(window) ?? [])
            window.disconnect(id);
        this._pending.delete(window);
    }

    _accepts(window) {
        const path = this._placement?.window;
        return Boolean(path) && this._owner !== null &&
            window.get_gtk_application_id() === BUS_NAME &&
            window.get_gtk_window_object_path() === path &&
            window.get_gtk_unique_bus_name() === this._owner;
    }

    /** The hotkey window: size it now, so that its first frame has the right size. */
    _adopt(window) {
        this._release();
        this._window = window;
        this._shown = false;
        this._windowSignals = [
            window.connect('unmanaged', () => this._guard(() => this._release())),
            // Leaving full screen restores the frame from before: place it again. The change
            // of full screen used up a skipped effect (GNOME's size change animation).
            window.connect('notify::fullscreen', () => this._guard(() => {
                this._place();
                this._skipEffect();
            })),
            // The window goes (kukka hides it): just before GNOME's close animation, which
            // then owns the actor.
            window.connect('unmanaging', () => this._guard(() => {
                this._hidden = false;
                this._skipEffect();
            })),
            // Before GNOME shows the window, its first buffer gives it its size. After that,
            // a new size or place can put a hidden window on its monitor.
            window.connect('size-changed', () => this._guard(() => {
                if (this._shown)
                    this._showWhenPlaced();
                else
                    this._hideUntilPlaced();
            })),
            window.connect('position-changed', () => this._guard(() => this._showWhenPlaced())),
        ];
        this._place();
        this._skipEffect();
    }

    /**
     * Before GNOME shows the window: when Mutter cannot put it fully on its screen at once,
     * the window stays invisible until it is there (_mapped, _showWhenPlaced), and GNOME
     * skips its open animation for this show. Mutter moves a window at once only when its
     * size stays (a new size waits for kukka's answer), so this is for a window larger than
     * the work area of its screen. A full-screen window is on its screen from its first
     * buffer: Mutter does not place it, and _place chose its monitor before.
     */
    _hideUntilPlaced() {
        const window = this._window;
        if (this._placement.position === 'fullscreen' || window.is_fullscreen())
            return;
        const size = window.get_frame_rect();
        const work = window.get_work_area_for_monitor(this._monitor());
        const actor = window.get_compositor_private();
        if (actor && (size.width > work.width || size.height > work.height)) {
            this._hidden = true;
            Main.wm.skipNextEffect(actor);
        }
    }

    /** Shows the hidden window when its frame is on its monitor. */
    _showWhenPlaced() {
        if (!this._hidden || !this._shown)
            return;
        const frame = this._window.get_frame_rect();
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
        const actor = this._window?.get_compositor_private();
        if (this._hidden && actor)
            actor.opacity = 255;
        this._hidden = false;
    }

    /**
     * With `animation_ms` 0 the window shows and hides at once: GNOME skips its next
     * animation of the window (the open animation after _adopt, the close animation after
     * `unmanaging`). With more than 0, GNOME's own animations play.
     */
    _skipEffect() {
        const actor = this._window?.get_compositor_private();
        if (actor && this._placement?.animation_ms === 0)
            Main.wm.skipNextEffect(actor);
    }

    _release() {
        this._show();
        for (const id of this._windowSignals)
            this._window?.disconnect(id);
        this._windowSignals = [];
        this._window = null;
    }

    /**
     * Reads the layout mode of Mutter (the property `layout-mode` of DisplayConfig: 1
     * logical, 2 physical). Without fractional scaling, the stage is in physical pixels.
     */
    _readLayout() {
        Gio.DBus.session.call('org.gnome.Mutter.DisplayConfig', '/org/gnome/Mutter/DisplayConfig',
            'org.gnome.Mutter.DisplayConfig', 'GetCurrentState', null, null,
            Gio.DBusCallFlags.NO_AUTO_START, -1, this._layoutCancellable,
            (connection, result) => this._guard(() => {
                const properties = connection.call_finish(result).get_child_value(3);
                const mode = properties.lookup_value('layout-mode', new GLib.VariantType('u'));
                this._physical = mode?.unpack() === 2;
                this._place();
            }));
    }

    /** The monitor of [hotkey] screen. */
    _monitor() {
        const display = global.display;
        switch (this._placement.screen) {
        case 'primary':
            return display.get_primary_monitor();
        case 'focused': {
            const focus = display.focus_window;
            return focus && focus !== this._window ? focus.get_monitor()
                : this._window.get_monitor();
        }
        default:
            return display.get_current_monitor();
        }
    }

    /** Puts the hotkey window at its frame, above other windows. */
    _place() {
        const window = this._window;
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
        // In full screen kukka asks for the state; the extension chooses the monitor.
        if (placement.position === 'fullscreen' || window.is_fullscreen()) {
            if (window.get_monitor() !== monitor)
                window.move_to_monitor(monitor);
            return;
        }
        // kukka gives rows and columns in logical pixels. In the physical layout one of them
        // is `scale` pixels of the stage.
        const scale = this._physical ? global.display.get_monitor_scale(monitor) : 1;
        const stage = size => 'pixels' in size ? {pixels: size.pixels * scale} : size;
        const frame = hotkeyFrame(placement.position, stage(placement.height),
            stage(placement.width), plain(window.get_work_area_for_monitor(monitor)),
            plain(global.display.get_monitor_geometry(monitor)));
        // First a move that keeps the size, into the work area: Mutter does it at once, also
        // to another monitor, and GNOME animates nothing (move_to_monitor starts GNOME's size
        // change animation, which shows the window on the old monitor). The new size waits
        // for kukka's answer (one round trip); Mutter keeps the place until then.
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
    _mapped(actor) {
        const window = actor.meta_window;
        if (window !== this._window)
            return;
        this._shown = true;
        if (this._hidden) {
            actor.opacity = 0;
            this._hiddenTimeout = GLib.timeout_add(GLib.PRIORITY_DEFAULT, HIDDEN_MAX_MS, () => {
                this._hiddenTimeout = 0;
                this._guard(() => this._show());
                return GLib.SOURCE_REMOVE;
            });
        }
        this._place();
        this._showWhenPlaced();
        Main.activateWindow(window);
    }
}

export default class KukkaHotkeyWindow extends Extension {
    enable() {
        this._placer = new Placer(e => console.error(`${this.uuid}:`, e));
    }

    disable() {
        this._placer?.destroy();
        this._placer = null;
    }
}
