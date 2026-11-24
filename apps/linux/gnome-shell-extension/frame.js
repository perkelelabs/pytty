// The frame of the kukka hotkey window: the same rule as kukka's core
// (crates/kukka-core/src/hotkey_frame.rs). test-frame.js checks both against one table.

/**
 * @param {string} position - top, bottom, left, right, center or fullscreen
 * @param {number} percent - share of the work area, 10 to 100
 * @param {{x: number, y: number, width: number, height: number}} work - the screen
 *   without panels and docks
 * @param {{x: number, y: number, width: number, height: number}} screen - the whole screen
 * @returns {{x: number, y: number, width: number, height: number}}
 */
export function hotkeyFrame(position, percent, work, screen) {
    const share = Math.min(Math.max(percent, 10), 100) / 100;
    // Sizes and offsets are not negative: Math.round rounds them half away from zero, as
    // Rust's f64::round does.
    const width = Math.round(work.width * share);
    const height = Math.round(work.height * share);
    switch (position) {
    case 'top':
        return {...work, height};
    case 'bottom':
        return {...work, y: work.y + (work.height - height), height};
    case 'left':
        return {...work, width};
    case 'right':
        return {...work, x: work.x + (work.width - width), width};
    case 'center':
        return {
            x: work.x + Math.round((work.width - width) / 2),
            y: work.y + Math.round((work.height - height) / 2),
            width,
            height,
        };
    default:
        return {...screen};
    }
}
