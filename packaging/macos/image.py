# How the window of the disk image looks. For dmgbuild.
from pathlib import Path

app = defines.get("app", "dist/OpenPad++.app")  # noqa: F821
here = Path("packaging/macos").resolve()

format = "ULFO"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = str(here.parent / "icon" / "openpad.icns")
background = str(here / "image.png")
window_rect = ((200, 160), (640, 400))
icon_size = 128
text_size = 13
icon_locations = {"OpenPad++.app": (170, 196), "Applications": (470, 196)}
# Hiding the ending “.app” here would leave a mark on the app, and the system
# would not take its signature for whole any more. It is hidden anyway.
