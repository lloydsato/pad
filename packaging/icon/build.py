#!/usr/bin/env python3
"""Makes the icon files for every system out of what `draw.py` draws.

Needs `rsvg-convert` (librsvg) and `convert` (ImageMagick). What it makes is
kept in the repository, so that building OpenPad++ needs neither of them.
"""

import struct
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

import draw

HERE = Path(__file__).parent
LINUX = [16, 24, 32, 48, 64, 128, 256, 512]
# For the title bar, the taskbar, and lists of files, at each scale of a screen.
WINDOWS = [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256]


def room(size):
    """As many pixels around it as icons have on macOS and GNOME. Small ones
    have a little less."""
    return size // 12 if size < 64 else size * draw.MARGIN // draw.SIZE


def picture(size, margin, shadow=False):
    command = ["rsvg-convert", "-w", str(size), "-h", str(size)]
    drawing = draw.icon(size, margin, shadow).encode()
    return subprocess.run(command, input=drawing, check=True, capture_output=True).stdout


def channels(size):
    """The pixels of an icon the way the small ones are stored on a Mac: first
    all of the opacity, then red, green and blue, in runs of up to 128 bytes."""
    command = ["convert", "PNG:-", "-depth", "8", "RGBA:-"]
    source = picture(size, room(size))
    pixels = subprocess.run(command, input=source, check=True, capture_output=True).stdout
    assert len(pixels) == size * size * 4
    packed = b"ARGB"
    for channel in (3, 0, 1, 2):
        values = pixels[channel::4]
        for start in range(0, len(values), 128):
            run = values[start : start + 128]
            packed += bytes([len(run) - 1]) + run
    return packed


def icns():
    png = lambda size: picture(size, room(size), shadow=size >= 64)
    parts = [
        (b"ic04", channels(16)),
        (b"ic05", channels(32)),
        (b"ic11", png(32)),
        (b"ic12", png(64)),
        (b"ic07", png(128)),
        (b"ic13", png(256)),
        (b"ic08", png(256)),
        (b"ic14", png(512)),
        (b"ic09", png(512)),
        (b"ic10", png(1024)),
    ]
    body = b"".join(name + struct.pack(">I", len(data) + 8) + data for name, data in parts)
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def ico(target):
    """Icons go nearly to the edge on Windows."""
    with TemporaryDirectory() as folder:
        images = [Path(folder) / f"{size}.png" for size in WINDOWS]
        for size, image in zip(WINDOWS, images):
            image.write_bytes(picture(size, size // 24))
        subprocess.run(["convert", *images, target], check=True)


def main():
    draw.main()
    for size in LINUX:
        (HERE / f"{size}.png").write_bytes(picture(size, room(size)))
    (HERE / "openpad.icns").write_bytes(icns())
    ico(HERE / "openpad.ico")


if __name__ == "__main__":
    main()
