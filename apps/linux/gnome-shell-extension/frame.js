// The frame of the kukka hotkey window: the same rule as kukka's core
// (crates/kukka-core/src/hotkey_frame.rs). test-frame.js checks both against one table.

/**
 * @param {string} position - top, bottom, left, right, center or fullscreen
 * @param {{share: number}|{pixels: number}} height - a share of the work area (0 to 1), or
 *   logical pixels (kukka turns rows into pixels)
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
