#!/usr/bin/env bash
# Installs or updates pytty's GNOME Shell extension for this user (`just ext-install`, also
# a step of `just install`). Writes the files that the preferences window installs (FILES
# in apps/linux/src/ui/gnome_extension.rs) to the same directory, each through a temporary
# file, and puts the UUID in enabled-extensions of org.gnome.shell (and takes it out of
# disabled-extensions). When all files are already the same, the lists do not change, and
# the script reminds you to log out and log in if GNOME Shell does not have the extension
# active. Removes the extensions of an older kukka/pytty (terminal-extensions@kukka.dev,
# hotkey-window@kukka.dev) with scripts/gnome-extension-uninstall.sh. On a desktop that is
# not GNOME it does nothing.
set -euo pipefail

if [[ "${XDG_CURRENT_DESKTOP:-}" != *GNOME* ]]; then
    echo "Skips the GNOME Shell extension: the desktop is not GNOME (XDG_CURRENT_DESKTOP=${XDG_CURRENT_DESKTOP:-})"
    exit 0
fi

scripts="$(dirname "$0")"
from="$scripts/../apps/linux/gnome-shell-extension"
extensions="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions"
uuid=pytty@perkelelabs.com
old_uuids=("terminal-extensions@kukka.dev" "hotkey-window@kukka.dev")
dir="$extensions/$uuid"

for old in "${old_uuids[@]}"; do
    if [[ -d "$extensions/$old" ]]; then
        echo "Removes the extension of an older PyTTY ($old)"
        "$scripts/gnome-extension-uninstall.sh" "$old"
    fi
done

written=0
mkdir -p "$dir"
for file in metadata.json extension.js frame.js windows.js; do
    if ! cmp -s "$from/$file" "$dir/$file"; then
        cp "$from/$file" "$dir/$file.new"
        mv "$dir/$file.new" "$dir/$file"
        written=1
    fi
done
if ((!written)); then
    echo "The GNOME Shell extension $uuid is up to date"
    if [[ -x /usr/bin/gnome-extensions ]]; then
        if info=$(LC_ALL=C /usr/bin/gnome-extensions info "$uuid" 2> /dev/null); then
            state=$(awk '/^[[:space:]]*State:[[:space:]]*/ { sub(/^[[:space:]]*State:[[:space:]]*/, ""); print; exit }' <<< "$info")
            if [[ "$state" != "ACTIVE" && "$state" != "ENABLED" ]]; then
                echo "The GNOME Shell extension $uuid is not active (State: ${state:-unknown}): log out and log in"
            fi
        else
            echo "GNOME Shell has not loaded it yet: log out and log in"
        fi
    fi
    exit 0
fi

# gjs (it comes with GNOME Shell) changes the lists as lists, and sync() waits until dconf
# has them. The /usr/bin path: Homebrew can be first in PATH.
# shellcheck disable=SC2016 # JavaScript, not shell
/usr/bin/gjs -c '
    const {Gio} = imports.gi;
    const uuid = ARGV[0];
    const settings = new Gio.Settings({schema_id: "org.gnome.shell"});
    const disabled = settings.get_strv("disabled-extensions");
    settings.set_strv("disabled-extensions", disabled.filter(entry => entry !== uuid));
    const enabled = settings.get_strv("enabled-extensions");
    if (!enabled.includes(uuid))
        settings.set_strv("enabled-extensions", [...enabled, uuid]);
    Gio.Settings.sync();' "$uuid"
echo "Installed the GNOME Shell extension $uuid in $dir"
echo "GNOME Shell on Wayland loads the new extension at the next login: log out and log in"
