// Checks frame.js against the tables of kukka's core tests. Run from the repository root:
//   gjs -m apps/linux/gnome-shell-extension/test-frame.js
// Prints "frame-check <table> <n> cases: ok" for each table, the cases that differ, and
// "frame-check <n> cases: ok|FAIL"; exits 1 on a difference.
import GLib from 'gi://GLib';
import System from 'system';

import {autoMaximizes, centred, fit, hotkeyFrame} from './frame.js';

const here = GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]);
const read = (...path) => {
    const file = GLib.build_filenamev([here, '..', '..', '..', 'crates', 'kukka-core', 'src',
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
    // the work area is maximized. The hotkey window that kukka sized for a screen of
    // 1600x968 opens on a screen of 1280x800 (extension-gnome, hotkey-size-screens).
    ['autoMaximizes', AUTO_MAXIMIZE_CASES, c => autoMaximizes(c.size, c.work),
        c => c.result,
        c => `${c.size.width}x${c.size.height} in ${c.work.width}x${c.work.height}`],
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
