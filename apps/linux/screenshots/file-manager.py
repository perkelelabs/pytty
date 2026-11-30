#!/usr/bin/env python3
"""A file manager for tests: org.freedesktop.FileManager1 on the session bus.

    python3 -I file-manager.py LOG

It writes each call to LOG as "<method> <URIs> <id>", where <id> says if the call had a startup
id, and answers a URI that contains "refuse" with an error.
"""

import sys

from gi.repository import Gio, GLib

INTERFACE = """
<node><interface name="org.freedesktop.FileManager1">
  <method name="ShowFolders"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
  <method name="ShowItems"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
</interface></node>
"""

loop = GLib.MainLoop()


def call(_connection, _sender, _path, _interface, method, parameters, invocation):
    uris, startup_id = parameters.unpack()
    with open(sys.argv[1], "a") as log:
        print(method, *uris, "id" if startup_id else "no-id", file=log)
    if any("refuse" in uri for uri in uris):
        invocation.return_dbus_error("org.freedesktop.DBus.Error.Failed", "The folder is locked")
    else:
        invocation.return_value(None)


def own(connection, _name):
    info = Gio.DBusNodeInfo.new_for_xml(INTERFACE).interfaces[0]
    connection.register_object("/org/freedesktop/FileManager1", info, call, None, None)


Gio.bus_own_name(
    Gio.BusType.SESSION,
    "org.freedesktop.FileManager1",
    Gio.BusNameOwnerFlags.NONE,
    own,
    None,
    lambda *_: loop.quit(),
)
loop.run()
