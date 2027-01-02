#!/usr/bin/env python3
"""Writes down what screen readers are told about a running app.

    packaging/linux/tell.py openpad

Needs `python3-gi` and `gir1.2-atspi-2.0`. Only try.sh uses it.
"""

import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

STATES = "focused selected checked expanded editable read_only modal pressed".split()


def about(node):
    """A line with everything that is known about something."""
    parts = [node.get_role_name(), f"“{node.get_name() or ''}”"]
    if description := node.get_description():
        parts.append(f"({description})")
    found = node.get_state_set()
    states = [name for name in STATES if found.contains(getattr(Atspi.StateType, name.upper()))]
    if not found.contains(Atspi.StateType.ENABLED):
        states.append("disabled")
    if states:
        parts.append(f"[{', '.join(states)}]")
    if text := node.get_text_iface():
        length = Atspi.Text.get_character_count(text)
        begin = Atspi.Text.get_text(text, 0, min(length, 60))
        caret = Atspi.Text.get_caret_offset(text)
        parts.append(f"{length} letters, caret at {caret}: {begin!r}")
    if value := node.get_value_iface():
        parts.append(f"value {Atspi.Value.get_current_value(value):g}")
    if component := node.get_component_iface():
        place = component.get_extents(Atspi.CoordType.WINDOW)
        parts.append(f"({place.x}, {place.y}, {place.width} x {place.height})")
    return " ".join(parts)


def tell(node, depth=0):
    print("  " * depth + about(node))
    for index in range(node.get_child_count()):
        if child := node.get_child_at_index(index):
            tell(child, depth + 1)


desktop = Atspi.get_desktop(0)
apps = [desktop.get_child_at_index(index) for index in range(desktop.get_child_count())]
wanted = [app for app in apps if app and sys.argv[1] in (app.get_name() or "").lower()]
for app in wanted:
    tell(app)
sys.exit(not wanted)
