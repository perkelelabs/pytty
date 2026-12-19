// The frames of pytty's windows: the same rules as pytty's core
// (crates/pytty-core/src/hotkey_frame.rs and window_placement.rs). test-frame.js checks both
// against the tables of the core. autoMaximizes is Mutter's rule, and the target keys,
// raiseOrder and WorkspaceHolds are rules of windows.js; each has a table of its own in
// test-frame.js.

/**
 * @param {string} position - top, bottom, left, right, center or fullscreen
 * @param {{share: number}|{pixels: number}} height - a share of the work area (0 to 1), or
 *   logical pixels (pytty turns rows into pixels)
 * @param {{share: number}|{pixels: number}} width - the same, with columns
 * @param {{x: number, y: number, width: number, height: number}} work - the screen
 *   without panels and docks
 * @param {{x: number, y: number, width: number, height: number}} screen - the whole screen
 * @returns {{x: number, y: number, width: number, height: number}}
 */
export function hotkeyFrame(position, height, width, work, screen) {
    const h = length(height, work.height);
    const w = length(width, work.width);
    // A window smaller than the work area is centred along its edge. Sizes and offsets are
    // not negative: Math.round rounds them half away from zero, as Rust's f64::round does.
    const centerX = work.x + Math.round((work.width - w) / 2);
    const centerY = work.y + Math.round((work.height - h) / 2);
    switch (position) {
    case 'top':
        return {x: centerX, y: work.y, width: w, height: h};
    case 'bottom':
        return {x: centerX, y: work.y + (work.height - h), width: w, height: h};
    case 'left':
        return {x: work.x, y: centerY, width: w, height: h};
    case 'right':
        return {x: work.x + (work.width - w), y: centerY, width: w, height: h};
    case 'center':
        return {x: centerX, y: centerY, width: w, height: h};
    default:
        return {...screen};
    }
}

/** A size along one side of the work area (`whole`), never more than `whole`. */
function length(size, whole) {
    const pixels = 'share' in size ? whole * size.share : size.pixels;
    return Math.min(Math.round(pixels), whole);
}

/** Mutter maximizes a new window that covers more than this share of the work area. */
const AUTO_MAXIMIZE = 0.8;

/**
 * Whether Mutter maximizes a new window of `size` that opens in `work` (with its
 * `auto-maximize` setting on). Mutter's rule, not the core's.
 * @param {{width: number, height: number}} size
 * @param {{width: number, height: number}} work
 */
export function autoMaximizes(size, work) {
    return size.width * size.height > AUTO_MAXIMIZE * work.width * work.height;
}

/** The step of the cascade of `centred`, as `CASCADE_STEP` of the core. */
const CASCADE_STEP = 32;

/**
 * A frame fitted into the work area: its width and height at most those of `work`, then
 * moved into `work` by the shortest way.
 * @param {{x: number, y: number, width: number, height: number}} frame
 * @param {{x: number, y: number, width: number, height: number}} work
 */
export function fit(frame, work) {
    const width = Math.min(frame.width, work.width);
    const height = Math.min(frame.height, work.height);
    return {
        x: Math.max(work.x, Math.min(frame.x, work.x + work.width - width)),
        y: Math.max(work.y, Math.min(frame.y, work.y + work.height - height)),
        width,
        height,
    };
}

/**
 * The frame of a window of `size` that has no saved position: its size fitted into `work`,
 * at the centre of `work`. While a corner in `taken` (the top left corners of the other
 * terminal windows on the screen, `[x, y]`) is less than half a step from the place in each
 * direction, the place moves one step down and to the right, as long as the window stays in
 * `work`. The offsets are not negative, so Math.round rounds as the core does.
 * @param {{width: number, height: number}} size
 * @param {{x: number, y: number, width: number, height: number}} work
 * @param {number[][]} taken
 */
export function centred(size, work, taken) {
    const width = Math.min(size.width, work.width);
    const height = Math.min(size.height, work.height);
    let x = work.x + Math.round((work.width - width) / 2);
    let y = work.y + Math.round((work.height - height) / 2);
    const near = (a, b) => Math.abs(a - b) < CASCADE_STEP / 2;
    // Each taken corner blocks one place at most.
    for (let i = 0; i < taken.length; i++) {
        const isTaken = taken.some(([tx, ty]) => near(tx, x) && near(ty, y));
        const fits = x + CASCADE_STEP + width <= work.x + work.width &&
            y + CASCADE_STEP + height <= work.y + work.height;
        if (!isTaken || !fits)
            break;
        x += CASCADE_STEP;
        y += CASCADE_STEP;
    }
    return {x, y, width, height};
}

// The keys of a target of a terminal window (windows.js, docs/linux.md "D-Bus contract 3").
export const TARGET_KEYS = ['state', 'screen', 'x', 'y', 'width', 'height', 'workspace',
    'all_workspaces', 'minimized', 'order', 'focus'];

/** Whether two targets are the same: then a new list keeps the work on the target. */
export function sameTarget(a, b) {
    return a === b || (!!a && !!b && TARGET_KEYS.every(k => a[k] === b[k]));
}

/**
 * The windows to raise when the restored window `shown` shows, from the first: `shown`, then
 * each restored window that shows on its workspace with a larger order, from the smallest.
 * Mutter has no call that puts one window just above another, so after the raises the
 * windows of that workspace are in their order.
 *
 * @param {{order: number, workspace: *, shown: boolean}} shown
 * @param {Array<{order: number, workspace: *, shown: boolean}>} windows - each restored window
 * @returns {Array<{order: number, workspace: *, shown: boolean}>}
 */
export function raiseOrder(shown, windows) {
    const above = windows.filter(w => w !== shown && w.shown &&
        w.workspace === shown.workspace && w.order > shown.order);
    return [shown, ...above.sort((a, b) => a.order - b.order)];
}

// The hold of a workspace with a terminal window that closes. pytty sends `Restarting`
// before it closes its windows, but the signal goes through the bus daemon and the unmaps
// go directly to Mutter, so a window can close first. GNOME then removes its workspace at
// once, and the saved numbers are wrong.
export const CLOSE_HOLD_MS = 1000;
// The hold of `Restarting`: the new pytty opens the windows again in this time.
export const RESTART_HOLD_MS = 10000;

/**
 * The workspaces that GNOME keeps at a relaunch. `keep(workspace, ms)` is
 * Main.wm.keepWorkspaceAlive, which replaces the timer of the workspace; `now()` gives
 * milliseconds.
 */
export class WorkspaceHolds {
    constructor(keep, now) {
        this._keep = keep;
        this._now = now;
        // Workspace -> when a terminal window on it closed.
        this._closed = new Map();
        this._restartEnd = 0;
    }

    /** A terminal window on `workspace` closes; null: on all workspaces. */
    closed(workspace) {
        const now = this._now();
        for (const [held, at] of this._closed) {
            if (now - at > CLOSE_HOLD_MS)
                this._closed.delete(held);
        }
        if (!workspace)
            return;
        this._closed.set(workspace, now);
        // A shorter timer would end the hold of `Restarting`.
        if (now >= this._restartEnd)
            this._keep(workspace, CLOSE_HOLD_MS);
    }

    /** `Restarting`: the workspaces of the open windows and of those that just closed. */
    restarting(workspaces) {
        const now = this._now();
        const held = new Set(workspaces);
        for (const [workspace, at] of this._closed) {
            if (now - at <= CLOSE_HOLD_MS)
                held.add(workspace);
        }
        this._closed.clear();
        this._restartEnd = now + RESTART_HOLD_MS;
        for (const workspace of held)
            this._keep(workspace, RESTART_HOLD_MS);
    }
}

/**
 * Decides what pressing the Quake visor shortcut does for the main PyTTY window(s).
 * No separate visor window is created: the normal PyTTY window slides down/up.
 */
export function visorDecision({windows, focusedId, phase = 'idle'}) {
    if (!windows || windows.length === 0)
        return {action: 'launch'};
    let target = focusedId !== null ? windows.find(w => w.id === focusedId) : null;
    if (!target) {
        const pool = windows.filter(w => !w.minimized && w.onActiveWorkspace);
        const list = pool.length > 0 ? pool : windows;
        target = list.reduce((best, w) => w.userTime > best.userTime ? w : best);
    }
    if (phase === 'showing')
        return {action: 'hide', id: target.id};
    if (phase === 'hiding')
        return {action: 'show', id: target.id};
    if (!target.minimized && target.onActiveWorkspace && target.id === focusedId)
        return {action: 'hide', id: target.id};
    return {action: 'show', id: target.id};
}

/**
 * Negative translation_y that lifts the window's bottom edge cleanly above the top edge
 * of its monitor.
 */
export function visorOffscreenY(frame, monitor) {
    return Math.min(-1, -(frame.y - monitor.y + frame.height));
}

/**
 * Remaining animation duration in milliseconds when starting (or reversing mid-flight)
 * from `currentY` toward `targetY`.
 */
export function visorRemainingMs(currentY, targetY, totalDistance, fullMs) {
    if (fullMs <= 0)
        return 0;
    const dist = Math.abs(targetY - currentY);
    if (dist <= 0.5)
        return 0;
    return Math.max(1, Math.round(fullMs * Math.min(1, dist / Math.max(1, totalDistance))));
}
