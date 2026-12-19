// Checks frame.js against the tables of pytty's core tests. Run from the repository root:
//   gjs -m apps/linux/gnome-shell-extension/test-frame.js
// Prints "frame-check <table> <n> cases: ok" for each table, the cases that differ, and
// "frame-check <n> cases: ok|FAIL"; exits 1 on a difference.
import GLib from 'gi://GLib';
import System from 'system';

import {TARGET_KEYS, WorkspaceHolds, autoMaximizes, centred, fit, hotkeyFrame, raiseOrder,
    sameTarget, visorDecision, visorOffscreenY, visorRemainingMs} from './frame.js';

const here = GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]);
const read = (...path) => {
    const file = GLib.build_filenamev([here, '..', '..', '..', 'crates', 'pytty-core', 'src',
        ...path]);
    return JSON.parse(new TextDecoder().decode(GLib.file_get_contents(file)[1]));
};
const rect = ([x, y, width, height]) => ({x, y, width, height});
const hotkey = read('hotkey_frame', 'cases.json');
const placement = read('window_placement', 'cases.json');
const AUTO_MAXIMIZE_CASES = [
    [1280, 774, 1280, 800, true],
    [1452, 774, 1280, 800, true],
    [1024, 640, 1280, 800, false],
    [1600, 387, 1280, 800, false],
    [1280, 774, 1600, 968, false],
    [1000, 820, 1000, 1000, true],
    [1000, 800, 1000, 1000, false],
].map(([width, height, workWidth, workHeight, result]) => ({
    size: {width, height}, work: {x: 0, y: 0, width: workWidth, height: workHeight}, result,
}));

// The restored windows of a restart show in the order of `maps` (their `order`), each one
// on the workspace `workspaces[order]`; at each show the extension raises the windows of
// raiseOrder. `stack`: the orders from the bottom to the top on each workspace.
const RAISE_CASES = [
    [[0, 1, 2], [0, 0, 0], [[0, 1, 2]]],
    [[1, 2, 0], [0, 0, 0], [[0, 1, 2]]],
    [[2, 1, 0], [0, 0, 0], [[0, 1, 2]]],
    [[2, 0, 1], [0, 0, 0], [[0, 1, 2]]],
    [[2, 1, 0], [0, 1, 0], [[0, 2], [1]]],
    [[3, 1, 2, 0], [1, 0, 1, 0], [[1, 3], [0, 2]]],
].map(([maps, workspaces, stack]) => ({maps, workspaces, stack}));

/** The stack after the shows of a case, with each raise of raiseOrder on the top. */
function stackAfter(c) {
    const windows = c.workspaces.map((workspace, order) => ({order, workspace, shown: false}));
    const stack = [];
    for (const order of c.maps) {
        const shown = windows[order];
        shown.shown = true;
        for (const w of raiseOrder(shown, windows)) {
            const at = stack.indexOf(w);
            if (at >= 0)
                stack.splice(at, 1);
            stack.push(w);
        }
    }
    const spaces = [...new Set(c.workspaces)].sort();
    return spaces.map(space => stack.filter(w => w.workspace === space).map(w => w.order));
}

const TARGET = {state: 'normal', screen: 'DP-1', x: 1, y: 2, width: 3, height: 4,
    workspace: 2, all_workspaces: false, minimized: true, order: 1, focus: true};
// Each key of a target that differs makes it a new target.
const SAME_TARGET_CASES = [
    {a: TARGET, b: {...TARGET}, result: true},
    {a: TARGET, b: null, result: false},
    ...TARGET_KEYS.map(key => ({a: TARGET, b: {...TARGET, [key]: undefined}, result: false,
        key})),
];

// The holds of the workspaces of a relaunch. Each event: [ms, 'close', workspace] (a
// terminal window on it closes) or [ms, 'restarting', [workspaces of the open windows]].
// `until`: when GNOME may remove each held workspace. GNOME keeps one timer for each
// workspace (keepWorkspaceAlive replaces it).
const HOLD_CASES = [
    // The unmap comes before Restarting (the signal goes through the bus daemon).
    {events: [[0, 'close', 'A'], [300, 'restarting', []]], until: {A: 10300}},
    // Restarting first, as pytty sends it: a later close does not shorten the hold.
    {events: [[0, 'restarting', ['A']], [100, 'close', 'A']], until: {A: 10000}},
    // A close more than 1 s before Restarting: only its own hold.
    {events: [[0, 'close', 'A'], [1500, 'restarting', ['B']]], until: {A: 1000, B: 11500}},
    // A window on all workspaces holds none.
    {events: [[0, 'close', null], [100, 'restarting', []]], until: {}},
    // A close after the hold of Restarting ended: its own hold again.
    {events: [[0, 'restarting', ['A']], [10500, 'close', 'A']], until: {A: 11500}},
];

const VISOR_DECISION_CASES = [
    {input: {windows: [], focusedId: null, phase: 'idle'}, want: {action: 'launch'}},
    {
        input: {
            windows: [{id: 1, minimized: false, onActiveWorkspace: true, userTime: 10}],
            focusedId: 1,
            phase: 'idle',
        },
        want: {action: 'hide', id: 1},
    },
    {
        input: {
            windows: [{id: 1, minimized: false, onActiveWorkspace: true, userTime: 10}],
            focusedId: 99,
            phase: 'idle',
        },
        want: {action: 'show', id: 1},
    },
    {
        input: {
            windows: [{id: 1, minimized: true, onActiveWorkspace: true, userTime: 10}],
            focusedId: 1,
            phase: 'idle',
        },
        want: {action: 'show', id: 1},
    },
    {
        input: {
            windows: [{id: 1, minimized: false, onActiveWorkspace: false, userTime: 10}],
            focusedId: 99,
            phase: 'idle',
        },
        want: {action: 'show', id: 1},
    },
    {
        input: {
            windows: [
                {id: 1, minimized: false, onActiveWorkspace: true, userTime: 5},
                {id: 2, minimized: false, onActiveWorkspace: true, userTime: 20},
                {id: 3, minimized: false, onActiveWorkspace: false, userTime: 99},
            ],
            focusedId: 1,
            phase: 'idle',
        },
        want: {action: 'hide', id: 1},
    },
    {
        input: {
            windows: [
                {id: 1, minimized: false, onActiveWorkspace: true, userTime: 5},
                {id: 2, minimized: false, onActiveWorkspace: true, userTime: 20},
                {id: 3, minimized: false, onActiveWorkspace: false, userTime: 99},
            ],
            focusedId: 99,
            phase: 'idle',
        },
        want: {action: 'show', id: 2},
    },
    {
        input: {
            windows: [{id: 1, minimized: false, onActiveWorkspace: true, userTime: 10}],
            focusedId: 1,
            phase: 'showing',
        },
        want: {action: 'hide', id: 1},
    },
    {
        input: {
            windows: [{id: 1, minimized: false, onActiveWorkspace: true, userTime: 10}],
            focusedId: 1,
            phase: 'hiding',
        },
        want: {action: 'show', id: 1},
    },
];

const VISOR_OFFSCREEN_CASES = [
    {frame: {x: 0, y: 32, width: 1728, height: 1048}, monitor: {x: 0, y: 0, width: 1728, height: 1080}, want: -1080},
    {frame: {x: 100, y: 532, width: 800, height: 600}, monitor: {x: 0, y: 500, width: 1920, height: 1080}, want: -632},
    {frame: {x: 0, y: 0, width: 800, height: 0}, monitor: {x: 0, y: 0, width: 800, height: 600}, want: -1},
];

const VISOR_REMAINING_CASES = [
    {args: [-1000, 0, 1000, 150], want: 150},
    {args: [-500, 0, 1000, 150], want: 75},
    {args: [-1000, 0, 1000, 0], want: 0},
    {args: [0, 0, 1000, 150], want: 0},
    {args: [-1, -1000, 1000, 100], want: 100},
    {args: [-999, -1000, 1000, 100], want: 1},
];

/** When each workspace of a case may go, after all its events. */
function holdsAfter(c) {
    let now = 0;
    const until = {};
    const holds = new WorkspaceHolds((workspace, ms) => (until[workspace] = now + ms),
        () => now);
    for (const [at, event, arg] of c.events) {
        now = at;
        if (event === 'close')
            holds.closed(arg);
        else
            holds.restarting(arg);
    }
    return until;
}

// Each table: its cases, the result of frame.js, the expected result, a name.
const tables = [
    ['hotkey_frame', hotkey.cases,
        c => hotkeyFrame(c.position, c.height, c.width, rect(c.work), rect(c.screen)),
        c => rect(c.frame),
        c => `${c.position} ${JSON.stringify(c.height)} x ${JSON.stringify(c.width)}`],
    ['fit', placement.fit, c => fit(rect(c.frame), rect(c.work)), c => rect(c.result),
        c => `${c.frame} in ${c.work}`],
    ['centred', placement.centred,
        c => centred({width: c.size[0], height: c.size[1]}, rect(c.work), c.taken),
        c => rect(c.result), c => `${c.size} in ${c.work} taken ${JSON.stringify(c.taken)}`],
    // Mutter's rule, not the core's: a window that opens with more than 80 % of the area of
    // the work area is maximized. The hotkey window that pytty sized for a screen of
    // 1600x968 opens on a screen of 1280x800 (extension-gnome, hotkey-size-screens).
    ['autoMaximizes', AUTO_MAXIMIZE_CASES, c => autoMaximizes(c.size, c.work),
        c => c.result,
        c => `${c.size.width}x${c.size.height} in ${c.work.width}x${c.work.height}`],
    ['raiseOrder', RAISE_CASES, stackAfter, c => c.stack,
        c => `shows ${c.maps} on ${c.workspaces}`],
    ['sameTarget', SAME_TARGET_CASES, c => sameTarget(c.a, c.b), c => c.result,
        c => c.key ?? JSON.stringify(c.b)],
    ['WorkspaceHolds', HOLD_CASES, holdsAfter, c => c.until,
        c => JSON.stringify(c.events)],
    ['visorDecision', VISOR_DECISION_CASES, c => visorDecision(c.input), c => c.want,
        c => JSON.stringify(c.input)],
    ['visorOffscreenY', VISOR_OFFSCREEN_CASES, c => visorOffscreenY(c.frame, c.monitor), c => c.want,
        c => `${JSON.stringify(c.frame)} on ${JSON.stringify(c.monitor)}`],
    ['visorRemainingMs', VISOR_REMAINING_CASES, c => visorRemainingMs(...c.args), c => c.want,
        c => JSON.stringify(c.args)],
];

let failed = 0, total = 0;
for (const [table, cases, got, want, name] of tables) {
    let bad = 0;
    for (const c of cases) {
        const g = JSON.stringify(got(c)), w = JSON.stringify(want(c));
        if (g !== w) {
            print(`frame-check ${table} ${name(c)}: FAIL (${g}, expected ${w})`);
            bad++;
        }
    }
    print(`frame-check ${table} ${cases.length} cases: ${bad === 0 ? 'ok' : 'FAIL'}`);
    failed += bad;
    total += cases.length;
}
print(`frame-check ${total} cases: ${failed === 0 ? 'ok' : 'FAIL'}`);
System.exit(failed === 0 ? 0 : 1);
