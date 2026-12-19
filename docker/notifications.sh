#!/usr/bin/env bash
# pytty's desktop notifications in the test GNOME Shell (COMPOSITOR=gnome, see session.sh, and
# scripts/gnome46.sh). The shell takes notifications only from an app that it knows by its
# desktop file.
#   notifications.sh --install            the shell installs pytty's desktop file (from /src,
#                                         also in the container of GNOME Shell 46) and the
#                                         script waits until the shell knows the app
#   notifications.sh <stem> <name> <n>    prints "<stem>-check <name>: ok|FAIL (<count>)": ok
#                                         when pytty has <n> notifications in the list of the
#                                         shell (the list that the dock counts) within 5 s
#   notifications.sh --click              clicks pytty's oldest notification, as the user
#                                         does in the list
#   notifications.sh --dismiss            closes pytty's oldest notification, as its close
#                                         button in the list does
#   notifications.sh --show-list          opens the list (the menu of the clock) for a
#                                         screenshot; --hide-list closes it
set -uo pipefail

shell_eval() {
    DBUS_SESSION_BUS_ADDRESS="$PYTTY_SHELL_BUS" gdbus call --session --dest org.gnome.Shell \
        --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "$1" |
        sed -E "s/^\(true, '\"?//; s/\"?'\)$//"
}

app=com.perkelelabs.PyTTY
# pytty's notifications, oldest first (GNOME Shell 46 and 50).
list="Main.messageTray.getSources().filter(s => s._appId === '$app').flatMap(s => s.notifications)"

case "$1" in
    --install)
        # In the applications directory of the user, which GNOME Shell sees within about 4 s
        # (a change in /usr/share/applications it does not see). The program of Exec must
        # exist; the shell starts pytty through D-Bus (DBusActivatable), not with Exec.
        shell_eval "const GLib = imports.gi.GLib;
            const dir = GLib.get_user_data_dir() + '/applications';
            GLib.mkdir_with_parents(dir, 0o755);
            const [, text] = GLib.file_get_contents('/src/apps/linux/data/$app.desktop');
            GLib.file_set_contents(dir + '/$app.desktop',
                new TextDecoder().decode(text).replace(/^Exec=pytty\$/m, 'Exec=true'))" > /dev/null
        for _ in $(seq 100); do
            known=$(shell_eval "imports.gi.Shell.AppSystem.get_default().lookup_app('$app.desktop') !== null")
            [[ "$known" == true ]] && exit
            sleep 0.1
        done
        echo "notifications.sh: the shell does not know $app.desktop ($known)" >&2
        exit 1
        ;;
    --click)
        shell_eval "$list[0]?.activate()" > /dev/null
        exit
        ;;
    --dismiss)
        shell_eval "$list[0]?.destroy()" > /dev/null
        exit
        ;;
    --show-list)
        shell_eval "Main.panel.statusArea.dateMenu.menu.open()" > /dev/null
        exit
        ;;
    --hide-list)
        shell_eval "Main.panel.statusArea.dateMenu.menu.close()" > /dev/null
        exit
        ;;
esac

for _ in $(seq 50); do
    count=$(shell_eval "$list.length")
    [[ "$count" == "$3" ]] && { echo "$1-check $2: ok ($count)"; exit; }
    sleep 0.1
done
echo "$1-check $2: FAIL ($count, expected $3)"
