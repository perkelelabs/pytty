// The terminal windows of kukka (docs/linux.md, "GNOME Shell extension"): the list of
// `GetWindows` with the target of each window, the work on each window until it is at its
// target, and the reports of where each window is.
//
// A target says where a window goes: `state` (normal, maximized or fullscreen), `screen`
// (a connector; absent: the screen with the pointer), `x` and `y` (logical pixels from the
// corner of that screen; absent: centred with a cascade), `width` and `height` (logical
// pixels; absent: the size that the window has). The target of a window that has not shown
// can also have `workspace` (an index), `all_workspaces` and `minimized`, which the extension
// applies before the window shows, and for a restored window `order` and `focus`: when it
// shows, the restored windows of its workspace go into their order, and the `focus` window
// gets the focus. The extension confirms each target with one `WindowFrame` with `placed`,
// and reports each other change of a window, with its workspace and minimized state.
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {WorkspaceHolds, autoMaximizes, centred, fit, raiseOrder, sameTarget} from './frame.js';

// The longest time that a window stays invisible while the extension corrects its opening,
// and the longest wait for a window to reach a target.
const HIDDEN_MAX_MS = 500;
const PLACE_MAX_MS = 500;
// A window is at its target when it stays there this long: GTK takes the configures of
// GNOME in this time.
const QUIET_MS = 100;
// The corrections again after GTK took an older configure (an opening that GNOME 50
// maximized).
const RETRIES = 3;
// A restored window that shows this long after its target came is not part of the restore
// any more (the user went to its workspace, or unminimized it): no raise, no focus.
const RESTORE_MS = 2000;
// Mutter 49 changed maximize() and unmaximize(): no flags.
const newApi = typeof Meta.Window.prototype.set_unmaximize_flags === 'function';
const maximize = w => newApi ? w.maximize() : w.maximize(Meta.MaximizeFlags.BOTH);
export const unmaximize = w => newApi ? w.unmaximize() : w.unmaximize(Meta.MaximizeFlags.BOTH);
export const maximizedAny = w => w.maximized_horizontally || w.maximized_vertically;

/** Whether GNOME maximizes a new window of `size` that opens in `work`. */
export function willMaximize(size, work) {
    const auto = typeof Meta.prefs_get_auto_maximize === 'function'
        ? Meta.prefs_get_auto_maximize() : true;
    return auto && autoMaximizes(size, work);
}

/** The state of a report, and of the compare with a target. */
function stateOf(w) {
    if (w.is_fullscreen())
        return 'fullscreen';
    if (w.maximized_horizontally && w.maximized_vertically)
        return 'maximized';
    if (maximizedAny(w))
        return 'other';
    return 'normal';
}

/** A rectangle of Mutter as a plain object. */
export function plain(rect) {
    return {x: rect.x, y: rect.y, width: rect.width, height: rect.height};
}

const sameRect = (a, b) => a.x === b.x && a.y === b.y && a.width === b.width &&
    a.height === b.height;
const nowMs = () => GLib.get_monotonic_time() / 1000;
const workspaceOf = w => w.is_on_all_workspaces() ? null : w.get_workspace();

/** The terminal windows of the kukka that owns the name. */
export class Windows {
    constructor(link) {
        this._link = link;
        // The last list of kukka: object path -> target or null.
        this._list = new Map();
        this._wins = new Map();
        // The messages to send: Win -> {confirm, report}, in the order of the first one.
        this._queue = new Map();
        this._idle = 0;
        this._focusIdle = 0;
        this._holds = new WorkspaceHolds(
            (workspace, ms) => Main.wm.keepWorkspaceAlive(workspace, ms), nowMs);
    }

    /** Shows each hidden window and forgets all: disable(), or kukka left. */
    destroy() {
        if (this._idle)
            GLib.source_remove(this._idle);
        this._idle = 0;
        if (this._focusIdle)
            GLib.source_remove(this._focusIdle);
        this._focusIdle = 0;
        this._queue.clear();
        for (const win of this._wins.values())
            win.destroy();
        this._wins.clear();
        this._list.clear();
    }

    /** Whether `path` is a terminal window in the last list. */
    listed(path) {
        return this._list.has(path);
    }

    has(window) {
        return this._wins.has(window);
    }

    adopt(window, mapped) {
        const win = new Win(this, this._link, window, mapped);
        this._wins.set(window, win);
        win.setTarget(this._list.get(win.path) ?? null);
    }

    /**
     * The reply of GetWindows, in one step: keep the list, acknowledge it, take the windows
     * that are in it now, give each window its target. A window that left the list is no
     * terminal window any more.
     */
    apply(serial, windows) {
        this._list = new Map(windows.map(w => [w.window, w.target ?? null]));
        this._link.call('Applied', new GLib.Variant('(u)', [serial]));
        this._link.examinePending();
        for (const win of [...this._wins.values()]) {
            if (this._list.has(win.path)) {
                win.setTarget(this._list.get(win.path));
            } else {
                this.forget(win);
                this._link.examine(win.window, win.phase === 'shown');
            }
        }
    }

    forget(win) {
        win.destroy();
        this._wins.delete(win.window);
        this._queue.delete(win);
    }

    mapped(actor) {
        this._wins.get(actor.meta_window)?.mapped(actor);
    }

    effect(actor) {
        this._wins.get(actor.meta_window)?.effect(actor);
    }

    grab(window, on) {
        this._wins.get(window)?.grab(on);
    }

    /** The numbers of the workspaces changed: each window reports its workspace again. */
    renumbered() {
        for (const win of this._wins.values())
            win.report();
    }

    /**
     * kukka restarts (`Restarting`): each workspace with a terminal window, or with one
     * that closed just before, stays for RESTART_HOLD_MS (frame.js), also when its last
     * window closes, so the saved numbers stay right.
     */
    keepWorkspaces() {
        this._holds.restarting([...this._wins.values()].map(win => workspaceOf(win.window))
            .filter(workspace => workspace));
    }

    /** A terminal window closes: its workspace stays for CLOSE_HOLD_MS (frame.js). */
    closing(win) {
        this._holds.closed(workspaceOf(win.window));
    }

    /**
     * A restored window shows: the restored windows of its workspace go into their order
     * (raiseOrder), and the `focus` window gets the focus from an idle source of low
     * priority, because GNOME 46 gives it to the window that showed last after the map.
     */
    restack(win) {
        if (!win.restoring())
            return;
        const restored = [...this._wins.values()].filter(w => w.order !== undefined)
            .map(w => ({win: w, order: w.order, workspace: w.window.get_workspace(),
                shown: w.phase === 'shown'}));
        const shown = restored.find(r => r.win === win);
        for (const r of raiseOrder(shown, restored))
            r.win.window.raise();
        this._focusIdle ||= GLib.idle_add(GLib.PRIORITY_LOW, () => {
            this._focusIdle = 0;
            this._link.guard(() => this._focus());
            return GLib.SOURCE_REMOVE;
        });
    }

    /** The `focus` window of a restore, when it shows on the workspace in use. */
    _focus() {
        const active = global.workspace_manager.get_active_workspace();
        const win = [...this._wins.values()].find(w => w.focus && w.phase === 'shown' &&
            w.restoring());
        if (win && !win.window.minimized && win.window.located_on_workspace(active))
            Main.activateWindow(win.window);
    }

    /**
     * Queues the confirmation or a report of `win` (`kind`), sent from an idle source:
     * never from the handler of a change of a window. The frame is read when it goes.
     */
    queue(win, kind) {
        const entry = this._queue.get(win) ?? {confirm: false, report: false};
        entry[kind] = true;
        // A report from before the confirmation is old: the confirmation has the frame of
        // now. Sent after it, kukka would file it as a change of the window.
        if (kind === 'confirm')
            entry.report = false;
        this._queue.set(win, entry);
        this._idle ||= GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._idle = 0;
            this._link.guard(() => this.flush());
            return GLib.SOURCE_REMOVE;
        });
    }

    /** Sends the queue, unless the state of the monitors is read now (the hold). */
    flush() {
        if (this._link.screens.held)
            return;
        const queue = [...this._queue];
        this._queue.clear();
        for (const [win, {confirm, report}] of queue) {
            if (confirm)
                win.send(true);
            if (report)
                win.send(false);
        }
    }

    /**
     * The top left corners of the other terminal windows on monitor `index`, in logical
     * pixels from its corner: where a window in work goes, else where it is.
     */
    corners(index, except) {
        const screens = this._link.screens;
        const corners = [];
        for (const win of this._wins.values()) {
            let rect = null;
            if (win === except)
                continue;
            if (win.target && win.goal && win.index === index)
                rect = win.goal;
            else if (!win.target && win.phase === 'shown' && win.window.get_monitor() === index)
                rect = win.window.get_frame_rect();
            if (rect) {
                const r = screens.toLogical(index, rect);
                corners.push([r.x, r.y]);
            }
        }
        return corners;
    }
}

/**
 * One terminal window, from its object path to its end. `phase`: new (no size yet), sized
 * (its first size, before GNOME shows it), shown. `target` is the target in work, or null.
 */
class Win {
    constructor(windows, link, window, mapped) {
        this._windows = windows;
        this._link = link;
        this._screens = link.screens;
        this.window = window;
        this.path = window.get_gtk_window_object_path();
        const frame = window.get_frame_rect();
        this.phase = mapped ? 'shown' : frame.width > 0 ? 'sized' : 'new';
        this.target = null;
        // The target came before the window showed: the extension corrects the opening.
        this.opening = false;
        // The Mutter monitor of the target, and the frame of the target in stage pixels.
        this.index = -1;
        this.goal = null;
        // The frame at the first size.
        this.first = frame.width > 0 ? plain(frame) : null;
        this.hidden = false;
        this.retries = 0;
        this._retrying = false;
        this._undone = false;
        this._watching = false;
        // A target with no size on a screen with a fractional scale: GTK draws the first
        // buffers at another scale and sizes the window again when it gets the scale of the
        // screen (risk R6). The window stays invisible until then, or until the limit.
        this._ownSize = false;
        // The physical layout: a window that opens maximized or full screen on a screen with
        // another scale has twice or half its frame until GTK has the scale of the screen. It
        // is invisible until its frame fits, at most HIDDEN_MAX_MS.
        this._unfit = false;
        // A move to a screen with another scale waits for the late configure (_correct).
        this._stale = false;
        // The places of a shown window for its target so far, and the check of the next quiet
        // moment (_check).
        this._moves = 0;
        this._checking = 0;
        this.grabbed = false;
        this._userWins = false;
        // A restored window: its place in the order of the windows, whether it had the
        // focus, and when its opening target came (restoring).
        this.order = undefined;
        this.focus = false;
        this._targetAt = 0;
        // The workspace and the minimized state of the opening are applied.
        this._desk = false;
        // The screen, the state and the frame of the last WindowFrame.
        this._sent = '';
        this._timer = 0;
        this._sources = new Set();
        this._signals = [
            ['size-changed', () => this._sizeChanged()],
            ['position-changed', () => this._changed('position')],
            ['notify::maximized-horizontally', () => this._maximizeChanged()],
            ['notify::maximized-vertically', () => this._changed('state')],
            ['notify::fullscreen', () => this._changed('state')],
            ['workspace-changed', () => this._changed('desk')],
            ['notify::minimized', () => this._changed('desk')],
            ['notify::on-all-workspaces', () => this._changed('desk')],
            ['unmanaging', () => windows.closing(this)],
            ['unmanaged', () => windows.forget(this)],
        ].map(([signal, handler]) => window.connect(signal, () => link.guard(handler)));
    }

    /** Shows the window if it is hidden, and leaves nothing behind. */
    destroy() {
        if (this.hidden)
            this._show();
        this._fitted();
        for (const id of this._sources)
            GLib.source_remove(id);
        this._sources.clear();
        for (const id of this._signals)
            this.window.disconnect(id);
        this._signals = [];
    }

    /** Runs `fn` after `ms`, or from an idle source with `ms` null; forgotten at destroy. */
    _later(ms, fn, priority = GLib.PRIORITY_DEFAULT) {
        const run = () => {
            this._sources.delete(id);
            this._link.guard(fn);
            return GLib.SOURCE_REMOVE;
        };
        const id = ms === null ? GLib.idle_add(priority, run)
            : GLib.timeout_add(priority, ms, run);
        this._sources.add(id);
        return id;
    }

    _cancel(id) {
        if (id && this._sources.delete(id))
            GLib.source_remove(id);
    }

    /** A target of the list, or null: no target. */
    setTarget(target) {
        if (sameTarget(target, this.target))
            return;
        if (!target) {
            // kukka cancelled the target: show the window, no confirmation.
            this._end();
            this.target = null;
            this.opening = false;
            this._report();
            return;
        }
        const again = this.opening && this.target;
        this.target = target;
        if (this.phase !== 'shown') {
            this.opening = true;
            this.order = target.order;
            this.focus = !!target.focus;
            this._targetAt = nowMs();
            this._open();
        } else if (again && target.state === 'normal' && this.goal) {
            // A new target while the opening is in work: the window stays hidden.
            if (target.screen)
                this.index = this._screens.index(target.screen);
            if (this.index < 0) {
                this._confirm();
                return;
            }
            this._aim();
            this._correct();
        } else {
            this.opening = false;
            this._cancel(this._timer);
            this._timer = 0;
            this._moves = 0;
            this._place();
        }
    }

    // ---- (a) The opening: the target came before GNOME showed the window.

    /** The target is there before the first buffer. */
    _open() {
        const t = this.target;
        this._toDesk();
        if (this._away()) {
            if (this.phase === 'sized')
                this._placeAway();
            return;
        }
        if (t.state === 'maximized' && t.screen) {
            // Maximized from its first frame on its screen, with GNOME's open animation.
            this.index = this._screens.index(t.screen);
            if (this.index >= 0 && this.index !== this.window.get_monitor())
                this.window.move_to_monitor(this.index);
        } else if (t.state === 'normal' && this.phase === 'sized') {
            this._firstSize();
        }
    }

    _sizeChanged() {
        if (this.phase !== 'new') {
            this._changed('size');
            return;
        }
        const again = this.phase === 'sized';
        this.phase = 'sized';
        this.first = plain(this.window.get_frame_rect());
        if (this.target && this.opening && this._away()) {
            if (!again)
                this._placeAway();
            return;
        }
        if (this.target?.state !== 'normal') {
            if (this.target && !again && this._screens.physical && !this._fits()) {
                this._unfit = true;
                this._skip();
            }
            return;
        }
        if (!again)
            this._firstSize();
        else if (this.goal && this.target.width === undefined) {
            // GTK sized the window again before the map: it has the scale of the screen.
            this._ownSize = false;
            this._aim();
        }
    }

    /**
     * The first size, before the map: the frame of the target, and whether the window is
     * invisible when it shows (its size is not that of the target, or GNOME maximizes it).
     */
    _firstSize() {
        const w = this.window;
        const t = this.target;
        this.index = t.screen ? this._screens.index(t.screen)
            : global.display.get_current_monitor();
        this.goal = null;
        if (this.index < 0)
            return;
        this._aim();
        this._ownSize = t.width === undefined &&
            !Number.isInteger(global.display.get_monitor_scale(this.index));
        const work = w.get_work_area_current_monitor();
        if (this.first.width !== this.goal.width || this.first.height !== this.goal.height ||
            willMaximize(this.first, work) || maximizedAny(w) || this._ownSize)
            this._hide();
    }

    /**
     * The workspace and the minimized state of the opening, before the window shows; once.
     * A workspace that does not exist is a new one at the end: Mutter adds one workspace.
     */
    _toDesk() {
        const t = this.target;
        const w = this.window;
        if (this._desk)
            return;
        this._desk = true;
        if (t.all_workspaces)
            w.stick();
        else if (t.workspace !== undefined)
            w.change_workspace_by_index(t.workspace, true);
        if (t.minimized)
            w.minimize();
    }

    /** The window does not show now: it is minimized, or on another workspace. */
    _away() {
        const active = global.workspace_manager.get_active_workspace();
        return this.window.minimized || !this.window.located_on_workspace(active);
    }

    /**
     * An opening that does not show now (no map until the user goes to its workspace or
     * unminimizes it): placed at its first size as a window that shows.
     */
    _placeAway() {
        this.opening = false;
        this._place();
    }

    /** A restored window shows less than RESTORE_MS after its opening target came. */
    restoring() {
        return this.order !== undefined && nowMs() - this._targetAt < RESTORE_MS;
    }

    _hide() {
        const actor = this.window.get_compositor_private();
        if (!actor)
            return;
        this.hidden = true;
        Main.wm.skipNextEffect(actor);
    }

    /**
     * GNOME's size change effect (GNOME 50 maximizes before the map) uses up the skipped
     * effect: skip again for the open animation.
     */
    effect(actor) {
        if ((this.hidden || this._unfit) && this.phase !== 'shown')
            Main.wm.skipNextEffect(actor);
    }

    mapped(actor) {
        if (this.phase === 'shown')
            return;
        this.phase = 'shown';
        if (this._unfit) {
            actor.opacity = 0;
            this._later(HIDDEN_MAX_MS, () => this._fitted());
        }
        this._windows.restack(this);
        const t = this.target;
        if (!t) {
            this._report();
        } else if (!this.opening) {
            // Placed while it did not show.
            this._wait();
        } else if (t.state === 'normal' && this.goal) {
            if (this.hidden)
                actor.opacity = 0;
            this._timer = this._later(HIDDEN_MAX_MS, () => this._confirm());
            // GNOME 49 and 50 maximize in an idle source after the placement: undo that
            // until the first idle after the map, and confirm after it.
            this._watching = true;
            this._later(null, () => {
                this._watching = false;
                this._placed();
            }, GLib.PRIORITY_LOW);
            this._correct();
        } else if (t.state === 'maximized' && t.screen && this.index >= 0) {
            this._wait();
        } else {
            // Full screen (kukka chose the monitor), maximized with no screen, a screen that
            // is not there: confirm.
            this._confirm();
        }
    }

    /** Undoes a maximize of GNOME, moves with the present size, asks for the size. */
    _correct() {
        const w = this.window;
        const g = this.goal;
        if (maximizedAny(w)) {
            this._undone = true;
            this._skip();
            unmaximize(w);
        }
        const from = this._screens.factor(w.get_monitor());
        w.move_frame(true, g.x, g.y);
        const r = w.get_frame_rect();
        if (r.width !== g.width || r.height !== g.height)
            w.move_resize_frame(true, g.x, g.y, g.width, g.height);
        // The physical layout, to a screen with another scale: GTK takes a configure of
        // before the move late, and the window gets the size of the old scale. The window
        // stays invisible until that (_retry corrects it), at most HIDDEN_MAX_MS.
        if (from !== this._screens.factor(w.get_monitor()))
            this._stale = true;
        this._placed();
    }

    _maximizeChanged() {
        if (this._watching && this.goal && maximizedAny(this.window) && !this._undone)
            this._correct();
        else
            this._changed('state');
    }

    /**
     * GTK took an older configure after the correction (the maximized one of GNOME 50), and
     * Mutter moved the window back: correct again from an idle source, at most 3 times.
     */
    _retry(what) {
        if (!this.hidden || this._retrying || this.retries >= RETRIES)
            return;
        const r = this.window.get_frame_rect();
        const g = this.goal;
        if (r.x === g.x && r.y === g.y &&
            (what !== 'size' || (r.width === g.width && r.height === g.height)))
            return;
        this._retrying = true;
        this._later(null, () => {
            this._retrying = false;
            this.retries++;
            if (this.hidden)
                this._correct();
        });
    }

    /**
     * The opening is at its frame: show the window, and confirm after the watch, once the
     * frame stays there QUIET_MS. In the physical layout GTK can take the configure of
     * before the move to a screen with another scale (GNOME 46): _retry corrects that.
     */
    _placed() {
        if (!this._atGoal())
            return;
        this._cancel(this._checking);
        this._checking = this._later(QUIET_MS, () => {
            this._checking = 0;
            if (!this._atGoal())
                return;
            if (this.hidden)
                this._show();
            if (!this._watching)
                this._confirm();
        });
    }

    _atGoal() {
        return this.opening && this.goal && this.phase === 'shown' && !this._ownSize &&
            !this._stale &&
            sameRect(this.window.get_frame_rect(), this.goal) && !maximizedAny(this.window);
    }

    // ---- (b) A target for a window that shows.

    _place() {
        const t = this.target;
        const w = this.window;
        // A late opening target with no screen, or a screen that is not there: no move.
        this.index = t.screen ? this._screens.index(t.screen) : -1;
        if (this.index < 0) {
            this._confirm();
            return;
        }
        // The hand of the user wins: no move, and the frame of the grab is a report.
        if (this.grabbed || this._userWins) {
            const after = this._userWins && !this.grabbed;
            this._userWins = false;
            this._confirm();
            if (after)
                this._windows.queue(this, 'report');
            return;
        }
        this._aim();
        this._moves++;
        if (this._at()) {
            this._wait();
            return;
        }
        const g = this.goal;
        const state = stateOf(w);
        // A state ends before the move and comes back after it, also when it is the state of
        // the target: move_to_monitor would leave the old screen the preferred screen of
        // Mutter, which moves the window back at the next change of the monitors.
        if (state !== 'normal') {
            this._skip();
            if (state === 'fullscreen')
                w.unmake_fullscreen();
            else
                unmaximize(w);
        }
        // With user_op: the screen becomes the preferred screen of Mutter.
        if (w.get_monitor() !== this.index)
            w.move_frame(true, g.x, g.y);
        w.move_resize_frame(true, g.x, g.y, g.width, g.height);
        if (t.state !== 'normal') {
            this._skip();
            if (t.state === 'maximized')
                maximize(w);
            else
                w.make_fullscreen();
        }
        this._wait();
    }

    /** Waits until the window is at the target, at most PLACE_MAX_MS from the target. */
    _wait() {
        // A change of the window in the calls of _place reached the target already.
        if (!this.target)
            return;
        this._timer ||= this._later(PLACE_MAX_MS, () => this._confirm());
        this._check();
    }

    /**
     * QUIET_MS after the last change: confirm when the window is at the target, else place
     * it again, at most 3 times. GNOME 46 moves the windows of a monitor that went away when
     * GTK takes the configure, after the signal, and moves a window back when GTK takes the
     * configure of before a move.
     */
    _check() {
        this._cancel(this._checking);
        this._checking = this._later(QUIET_MS, () => {
            this._checking = 0;
            if (!this.target)
                return;
            if (this._at())
                this._confirm();
            else if (this._moves <= RETRIES)
                this._place();
        });
    }

    /**
     * The window is at the target: in the normal state at its frame; in the maximized or
     * full screen state of the target on its screen; or tiled by GNOME on that screen.
     */
    _at() {
        const w = this.window;
        const state = stateOf(w);
        const here = w.get_monitor() === this.index;
        if (state === 'other')
            return here;
        if (this.target.state === 'normal')
            return state === 'normal' && sameRect(w.get_frame_rect(), this.goal);
        return state === this.target.state && here;
    }

    // ---- Both

    /** The frame of the target in stage pixels, fitted into the work area of `index`. */
    _aim() {
        const t = this.target;
        const screens = this._screens;
        const now = this.phase === 'shown' ? this.window.get_frame_rect() : this.first;
        const f = screens.factor(this.window.get_monitor());
        const size = t.width !== undefined ? {width: t.width, height: t.height}
            : {width: now.width / f, height: now.height / f};
        const work = screens.workLogical(this.index, this.window);
        const frame = t.x !== undefined ? fit({x: t.x, y: t.y, ...size}, work)
            : centred(size, work, this._windows.corners(this.index, this));
        this.goal = screens.toStage(this.index, frame);
    }

    /** GNOME's animation of the next change of the state would show a copy: skip it. */
    _skip() {
        const actor = this.window.get_compositor_private();
        if (actor)
            Main.wm.skipNextEffect(actor);
    }

    _show() {
        this.hidden = false;
        const actor = this.window.get_compositor_private();
        if (actor)
            actor.opacity = 255;
    }

    /** The frame fills the work area (maximized) or the monitor (full screen). */
    _fits() {
        const w = this.window;
        const index = w.get_monitor();
        const want = w.is_fullscreen() ? global.display.get_monitor_geometry(index)
            : w.get_work_area_for_monitor(index);
        return sameRect(w.get_frame_rect(), want);
    }

    /** The frame of an opening in a state fits, or the limit passed: the window shows. */
    _fitted() {
        if (!this._unfit)
            return;
        this._unfit = false;
        const actor = this.window.get_compositor_private();
        if (actor && !this.hidden)
            actor.opacity = 255;
    }

    /** Ends the work on a target: no timer, the window shows. */
    _end() {
        this._cancel(this._timer);
        this._timer = 0;
        this._ownSize = false;
        this._cancel(this._checking);
        this._checking = 0;
        if (this.hidden)
            this._show();
    }

    /** The window is at its target, or the extension does not move it: tell kukka. */
    _confirm() {
        this._end();
        this.target = null;
        this.opening = false;
        this._windows.queue(this, 'confirm');
    }

    _changed(what) {
        if (what === 'desk') {
            // The extension moves an opening to its workspace itself.
            if (!this.target)
                this.report();
            return;
        }
        if (this._unfit && this._fits())
            this._fitted();
        if (this.phase !== 'shown')
            return;
        if (this._ownSize && what === 'size' && this.opening && this.goal) {
            // GTK has the scale of the screen now: the window is centred with this size.
            const r = this.window.get_frame_rect();
            if (r.width !== this.goal.width || r.height !== this.goal.height) {
                this._ownSize = false;
                this._aim();
                this._correct();
                return;
            }
        }
        if (this.target && this.opening && this.goal) {
            if (what === 'size' && !sameRect(this.window.get_frame_rect(), this.goal))
                this._stale = false;
            if (what !== 'state')
                this._retry(what);
            this._placed();
        } else if (this.target) {
            this._check();
        } else {
            this._report();
        }
    }

    /**
     * The workspace or the minimized state changed, or the numbers of the workspaces: also
     * for a window that has not shown (minimized, or on another workspace).
     */
    report() {
        if (this.phase !== 'new' && !this.target && !this.grabbed)
            this._windows.queue(this, 'report');
    }

    /** A change that is not the work on a target: kukka files it. */
    _report() {
        if (this.phase === 'shown' && !this.target && !this.grabbed)
            this._windows.queue(this, 'report');
    }

    grab(on) {
        this.grabbed = on;
        if (on) {
            // The hand of the user wins over a target in work.
            if (this.target && !this.opening)
                this._confirm();
            return;
        }
        if (this._screens.held)
            this._userWins = true;
        this._report();
        // The end of a grab is the one handler that sends.
        this._windows.flush();
    }

    /**
     * The workspace of the window: its index, or none for a window on all workspaces; and
     * `all_workspaces` only on the primary screen. With `workspaces-only-on-primary` (the
     * GNOME default) each window on another screen is on all workspaces, and Mutter does
     * not say if the user asked for it.
     */
    _deskNow() {
        const w = this.window;
        const all = w.is_on_all_workspaces();
        const onlyPrimary = Meta.prefs_get_workspaces_only_on_primary();
        return {
            workspace: all ? null : w.get_workspace()?.index() ?? null,
            all: all && (!onlyPrimary || w.get_monitor() === global.display.get_primary_monitor()),
            minimized: w.minimized,
        };
    }

    /** `WindowFrame` with the frame and the state now; `placed`: the confirmation. */
    send(placed) {
        const w = this.window;
        const index = w.get_monitor();
        const screen = this._screens.connector(index);
        if (!screen)
            return;
        const v = (type, value) => new GLib.Variant(type, value);
        const state = stateOf(w);
        const r = state === 'normal' ? this._screens.toLogical(index, w.get_frame_rect()) : null;
        const desk = this._deskNow();
        // A report of what kukka has already (GNOME sizes a maximized window again after
        // its move to a monitor) would make the screen of the window its home: none.
        const sent = JSON.stringify([screen, state, r, desk]);
        if (!placed && sent === this._sent)
            return;
        this._sent = sent;
        const frame = {window: v('s', this.path), screen: v('s', screen), state: v('s', state),
            placed: v('b', placed), all_workspaces: v('b', desk.all),
            minimized: v('b', desk.minimized)};
        if (desk.workspace !== null)
            frame.workspace = v('u', desk.workspace);
        if (r) {
            Object.assign(frame, {x: v('d', r.x), y: v('d', r.y), width: v('d', r.width),
                height: v('d', r.height)});
        }
        this._link.call('WindowFrame', new GLib.Variant('(a{sv})', [frame]));
    }
}
