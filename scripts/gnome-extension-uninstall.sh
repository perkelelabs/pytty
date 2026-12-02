#!/usr/bin/env bash
# Removes kukka's GNOME Shell extension for this user (`just ext-uninstall [uuid]`):
#   scripts/gnome-extension-uninstall.sh [uuid]   default: the UUID below
# Takes the UUID out of enabled-extensions and disabled-extensions of org.gnome.shell (the
# other entries keep their order), then removes the directory of the extension. GNOME Shell
# turns the extension off at once; its code stays in the memory of the shell until the next
# login and does nothing. Nothing to remove is no error. Not `gnome-extensions uninstall`:
# GNOME Shell 46 ignores an extension that it did not load and keeps it in the list, and it
# needs a running GNOME Shell. Each program has its /usr/bin path: Homebrew can be first in
# PATH, and its gsettings has no dconf.
set -euo pipefail

uuid="${1-terminal-extensions@kukka.dev}"
if (($# > 1)) || [[ -z "$uuid" || "$uuid" != *@* || "$uuid" == */* ]]; then
    echo "usage: $0 [uuid]: a UUID has an @ and no /" >&2
    exit 2
fi

# The lists, with gjs (it comes with GNOME Shell): set_strv keeps the other entries as
# they are, and sync() waits until dconf has them. No session bus (a login on the text
# console): dbus-run-session starts one for dconf.
if [[ -x /usr/bin/gjs ]]; then
    # shellcheck disable=SC2016 # JavaScript, not shell
    gjs=(/usr/bin/gjs -c '
        const {Gio} = imports.gi;
        const uuid = ARGV[0];
        if (!Gio.SettingsSchemaSource.get_default()?.lookup("org.gnome.shell", true)) {
            print("No schema org.gnome.shell: no list to change");
        } else {
            const settings = new Gio.Settings({schema_id: "org.gnome.shell"});
            let changed = false;
            for (const key of ["enabled-extensions", "disabled-extensions"]) {
                const list = settings.get_strv(key);
                if (!list.includes(uuid))
                    continue;
                if (!settings.set_strv(key, list.filter(entry => entry !== uuid))) {
                    printerr(`Cannot change ${key} of org.gnome.shell`);
                    imports.system.exit(1);
                }
                print(`Removed ${uuid} from ${key}`);
                changed = true;
            }
            Gio.Settings.sync();
            if (!changed)
                print(`${uuid} is in no list of org.gnome.shell`);
        }' "$uuid")
    if [[ -z "${DBUS_SESSION_BUS_ADDRESS:-}" && ! -S "${XDG_RUNTIME_DIR:-/nonexistent}/bus" ]]; then
        # No GVfs: it would start on that bus and complain when the bus ends.
        GIO_USE_VFS=local /usr/bin/dbus-run-session --dbus-daemon=/usr/bin/dbus-daemon -- "${gjs[@]}"
    else
        "${gjs[@]}"
    fi
else
    echo "No /usr/bin/gjs (no GNOME Shell): no list to change"
fi

dir="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$uuid"
if [[ -e "$dir" || -L "$dir" ]]; then
    /usr/bin/rm -rf -- "$dir"
    echo "Removed $dir"
else
    echo "No directory $dir"
fi
