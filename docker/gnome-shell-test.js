// GNOME Shell automation module for the headless test session (`COMPOSITOR=gnome`, see
// session.sh): unsafe mode lets the checks read window frames through org.gnome.Shell.Eval
// and take screenshots, no notification banners cover the windows, and a virtual keyboard
// and pointer give windows the keyboard focus (GTK's "active" state) and a pointer position.
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

let devices = [];

export function init() {
    Main.messageTray.bannerBlocked = true;
    global.context.unsafe_mode = true;
    const seat = Clutter.get_default_backend().get_default_seat();
    devices = [Clutter.InputDeviceType.KEYBOARD_DEVICE, Clutter.InputDeviceType.POINTER_DEVICE]
        .map(type => seat.create_virtual_device(type));
    // For Eval: kukkaPointerTo(x, y) moves the pointer (docker/quick-frame.sh --pointer).
    globalThis.kukkaPointerTo = (x, y) =>
        devices[1].notify_absolute_motion(GLib.get_monotonic_time(), x, y);
    globalThis.kukkaWatchEffects = watchEffects;
}

// For Eval: kukkaWatchEffects() records GNOME's animations of kukka windows from now on, and
// kukkaEffects() reads the last show and hide (docker/quick-frame.sh --effects). It connects
// after GNOME's window manager and after the extensions, so it sees what they did: GNOME's
// open animation starts with opacity 0 and a small scale, and its close animation keeps the
// window on the screen for 150 ms or more after the window goes.
function watchEffects() {
    if (globalThis.kukkaEffects)
        return;
    let map = 'none', close = 'none';
    const look = actor => {
        const r = actor.meta_window.get_frame_rect();
        return `opacity=${actor.opacity} scale=${actor.scale_x}x${actor.scale_y} ` +
            `${r.x},${r.y} ${r.width}x${r.height}`;
    };
    global.window_manager.connect('map', (_wm, actor) => {
        const window = actor.meta_window;
        if (window?.get_gtk_application_id() !== 'dev.kukka.Kukka' ||
            window.get_title() === 'Preferences')
            return;
        const animated = actor.opacity < 255 || actor.scale_x < 1 ? 'animated' : 'instant';
        map = `${animated} map: ${look(actor)}`;
        close = 'none';
        const painted = global.stage.connect('after-paint', () => {
            global.stage.disconnect(painted);
            map += `; first frame: ${look(actor)}`;
        });
        const unmanaging = window.connect('unmanaging', () => {
            window.disconnect(unmanaging);
            const start = GLib.get_monotonic_time();
            actor.connect('destroy', () => {
                const ms = Math.round((GLib.get_monotonic_time() - start) / 1000);
                close = `${ms < 50 ? 'instant' : 'animated'} (${ms} ms)`;
            });
        });
    });
    globalThis.kukkaEffects = () => `map=${map} close=${close}`;
}

// The shell runs this after its start and quits when it ends.
export async function run() {
    await new Promise(() => {});
}
