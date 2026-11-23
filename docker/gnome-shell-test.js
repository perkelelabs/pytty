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
}

// The shell runs this after its start and quits when it ends.
export async function run() {
    await new Promise(() => {});
}
