#!/usr/bin/env python3
"""Makes the icon files for every system out of what `draw.py` draws.

Needs `rsvg-convert` (librsvg) and `convert` (ImageMagick). What it makes is
kept in the repository, so that building Pad needs neither of them.
"""

import struct
import subprocess
from pathlib import Path

HERE = Path(__file__).parent
SIZES = [16, 32, 48, 64, 128, 256, 512, 1024]


def source(size):
    return HERE / (f"pad-{size}.svg" if size in (16, 32) else "pad.svg")


def channels(size):
    """The pixels of an icon the way the small ones are stored on a Mac: first
    all of the opacity, then red, green and blue, in runs of up to 128 bytes."""
    command = ["convert", HERE / f"{size}.png", "-depth", "8", "RGBA:-"]
    pixels = subprocess.run(command, check=True, capture_output=True).stdout
    assert len(pixels) == size * size * 4
    packed = b"ARGB"
    for channel in (3, 0, 1, 2):
        values = pixels[channel::4]
        for start in range(0, len(values), 128):
            run = values[start : start + 128]
            packed += bytes([len(run) - 1]) + run
    return packed


def icns():
    png = lambda size: (HERE / f"{size}.png").read_bytes()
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


def main():
    subprocess.run(["python3", HERE / "draw.py"], check=True)
    for size in SIZES:
        target = HERE / f"{size}.png"
        command = ["rsvg-convert", "-w", str(size), "-h", str(size), source(size), "-o", target]
        subprocess.run(command, check=True)
    (HERE / "pad.icns").write_bytes(icns())
    images = [HERE / f"{size}.png" for size in (16, 32, 48, 64, 128, 256)]
    subprocess.run(["convert", *images, HERE / "pad.ico"], check=True)


if __name__ == "__main__":
    main()
