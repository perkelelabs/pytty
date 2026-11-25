// Checks frame.js against the table of kukka's core tests. Run from the repository root:
//   gjs -m apps/linux/gnome-shell-extension/test-frame.js
// Prints "frame-check <n> cases: ok" or the cases that differ, and exits 1 on a difference.
import GLib from 'gi://GLib';
import System from 'system';

import {hotkeyFrame} from './frame.js';

const here = GLib.path_get_dirname(GLib.filename_from_uri(import.meta.url)[0]);
const table = GLib.build_filenamev([here, '..', '..', '..', 'crates', 'kukka-core', 'src',
    'hotkey_frame', 'cases.json']);
const [, bytes] = GLib.file_get_contents(table);
const {cases} = JSON.parse(new TextDecoder().decode(bytes));
const rect = ([x, y, width, height]) => ({x, y, width, height});

let failed = 0;
for (const c of cases) {
    const got = hotkeyFrame(c.position, c.height, c.width, rect(c.work), rect(c.screen));
    const want = rect(c.frame);
    if (JSON.stringify(got) !== JSON.stringify(want)) {
        const size = `${JSON.stringify(c.height)} x ${JSON.stringify(c.width)}`;
        print(`frame-check ${c.position} ${size}: FAIL (${JSON.stringify(got)}, expected ${JSON.stringify(want)})`);
        failed++;
    }
}
print(`frame-check ${cases.length} cases: ${failed === 0 ? 'ok' : 'FAIL'}`);
System.exit(failed === 0 ? 0 : 1);
