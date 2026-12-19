"""Queries pytty's terminal through AT-SPI, as a screen reader would.

Usage (from a PYTTY_DEBUG_SCRIPT `exec` step, app started with GTK_A11Y=atspi):
    python3 -I /src/docker/a11y-check.py EXPECTED_TEXT
Exits 0 when a ROLE_TERMINAL object's text contains EXPECTED_TEXT.
    python3 -I /src/docker/a11y-check.py --named NAME ROLE [DESCRIPTION]
Exits 0 when an object of the role ROLE (its AT-SPI role name) is named NAME, and with
DESCRIPTION when it also has that description.
"""
import sys

import pyatspi
from gi.repository import Atspi


def walk(accessible):
    yield accessible
    for index in range(accessible.childCount):
        child = accessible.getChildAtIndex(index)
        if child is not None:
            yield from walk(child)


def pytty_apps():
    for app in pyatspi.Registry.getDesktop(0):
        if app is not None and "pytty" in (app.name or "").lower():
            yield app


def named(name, role, description=None):
    found = [
        (a.getRoleName(), a.description)
        for app in pytty_apps()
        for a in walk(app)
        if a.name == name
    ]
    ok = any(r == role and description in (None, d) for r, d in found)
    print(f"a11y: {'PASS' if ok else 'FAIL'}, {name!r} as {role}: found as {found}")
    return 0 if ok else 1


def main(expected):
    for app in pyatspi.Registry.getDesktop(0):
        if app is None or "pytty" not in (app.name or "").lower():
            continue
        for accessible in walk(app):
            if accessible.getRole() != pyatspi.ROLE_TERMINAL:
                continue
            text = accessible.queryText()
            contents = text.getText(0, -1)
            caret = text.caretOffset
            line = Atspi.Text.get_string_at_offset(accessible, caret, Atspi.TextGranularity.LINE).content
            print(f"a11y: app={app.name!r} role=terminal chars={len(contents)} caret={caret}")
            print(f"a11y: text={contents[:160]!r}")
            print(f"a11y: line at caret={line!r}")
            ok = expected in contents
            print("a11y: PASS" if ok else f"a11y: FAIL, {expected!r} not in text")
            return 0 if ok else 1
    print("a11y: FAIL, no terminal found")
    return 2


if __name__ == "__main__":
    if sys.argv[1] == "--named":
        sys.exit(named(*sys.argv[2:5]))
    sys.exit(main(sys.argv[1]))
