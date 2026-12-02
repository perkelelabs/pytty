// Checks frame.js against the tables of kukka's core tests. Run from the repository root:
//   gjs -m apps/linux/gnome-shell-extension/test-frame.js
// Prints "frame-check <table> <n> cases: ok" for each table, the cases that differ, and
// "frame-check <n> cases: ok|FAIL"; exits 1 on a difference.
import GLib from 'gi://GLib';
import System from 'system';

import {centred, fit, hotkeyFrame} from './frame.js';

const here = GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]);
const read = (...path) => {
    const file = GLib.build_filenamev([here, '..', '..', '..', 'crates', 'kukka-core', 'src',
        ...path]);
    return JSON.parse(new TextDecoder().decode(GLib.file_get_contents(file)[1]));
};
const rect = ([x, y, width, height]) => ({x, y, width, height});
const hotkey = read('hotkey_frame', 'cases.json');
const placement = read('window_placement', 'cases.json');

// Each table: its cases, the frame that frame.js gives, the expected frame, a name.
const tables = [
    ['hotkey_frame', hotkey.cases,
        c => hotkeyFrame(c.position, c.height, c.width, rect(c.work), rect(c.screen)),
        c => c.frame, c => `${c.position} ${JSON.stringify(c.height)} x ${JSON.stringify(c.width)}`],
    ['fit', placement.fit, c => fit(rect(c.frame), rect(c.work)), c => c.result,
        c => `${c.frame} in ${c.work}`],
    ['centred', placement.centred,
        c => centred({width: c.size[0], height: c.size[1]}, rect(c.work), c.taken),
        c => c.result, c => `${c.size} in ${c.work} taken ${JSON.stringify(c.taken)}`],
];

let failed = 0, total = 0;
for (const [table, cases, got, want, name] of tables) {
    let bad = 0;
    for (const c of cases) {
        const g = JSON.stringify(got(c)), w = JSON.stringify(rect(want(c)));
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
