# How the window of the disk image looks. For dmgbuild.
from pathlib import Path

app = defines.get("app", "dist/Pad.app")  # noqa: F821
here = Path("packaging/macos").resolve()

format = "ULFO"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = str(here.parent / "icon" / "pad.icns")
background = str(here / "image.png")
window_rect = ((200, 160), (640, 400))
icon_size = 128
text_size = 13
icon_locations = {"Pad.app": (170, 196), "Applications": (470, 196)}
hide_extensions = ["Pad.app"]
