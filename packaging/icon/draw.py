#!/usr/bin/env python3
"""Draws the icon of Pad: a writing pad with a cursor in it.

Writes `pad.svg`, two small ones that are drawn on the pixels of their size, and
the logo that is shown inside of the app. `build.py` makes the files for each
system out of them.
"""

from math import cos, radians, sin, sqrt, tan
from pathlib import Path

HERE = Path(__file__).parent
SIZE = 1024
# The shape of icons on macOS: this much margin, this much rounding, and corners
# that begin to turn long before the quarter circle would.
MARGIN, RADIUS, SMOOTHING = 100, 185.4, 0.6


def shape(x, y, width, height, radius=RADIUS, smoothing=SMOOTHING):
    """A rectangle with continuous corners."""
    reach = (1 + smoothing) * radius
    arc = 90 * (1 - smoothing)
    length = sin(radians(arc / 2)) * radius * sqrt(2)
    angle = (90 - arc) / 2
    near = radius * tan(radians(angle / 2))
    beta = 45 * smoothing
    c = near * cos(radians(beta))
    d = c * tan(radians(beta))
    b = (reach - length - c - d) / 3
    a = 2 * b
    r = radius
    right, bottom = x + width, y + height
    f = lambda *values: " ".join(f"{value:.2f}".rstrip("0").rstrip(".") for value in values)
    return "".join(
        [
            f"M{f(right - reach, y)}",
            f"c{f(a, 0, a + b, 0, a + b + c, d)}",
            f"a{f(r, r)} 0 0 1 {f(length, length)}",
            f"c{f(d, c, d, b + c, d, a + b + c)}",
            f"L{f(right, bottom - reach)}",
            f"c{f(0, a, 0, a + b, -d, a + b + c)}",
            f"a{f(r, r)} 0 0 1 {f(-length, length)}",
            f"c{f(-c, d, -(b + c), d, -(a + b + c), d)}",
            f"L{f(x + reach, bottom)}",
            f"c{f(-a, 0, -(a + b), 0, -(a + b + c), -d)}",
            f"a{f(r, r)} 0 0 1 {f(-length, -length)}",
            f"c{f(-d, -c, -d, -(b + c), -d, -(a + b + c))}",
            f"L{f(x, y + reach)}",
            f"c{f(0, -a, 0, -(a + b), d, -(a + b + c))}",
            f"a{f(r, r)} 0 0 1 {f(length, -length)}",
            f"c{f(c, -d, b + c, -d, a + b + c, -d)}",
            "Z",
        ]
    )


def gradient(name, *stops):
    parts = "".join(
        f'<stop offset="{at}" stop-color="{color}"'
        + (f' stop-opacity="{opacity}"' if opacity != 1 else "")
        + "/>"
        for at, color, opacity in stops
    )
    return f'<linearGradient id="{name}" x1="0" y1="0" x2="0" y2="1">{parts}</linearGradient>'


def cursor(x, top, bottom, serif):
    """A text cursor, whose ends bend towards the middle."""
    bend = serif * 0.34
    return (
        f"M{x - serif} {top}C{x - serif * 0.45} {top} {x} {top + bend * 0.25} {x} {top + bend}"
        f"C{x} {top + bend * 0.25} {x + serif * 0.45} {top} {x + serif} {top}"
        f"M{x - serif} {bottom}C{x - serif * 0.45} {bottom} {x} {bottom - bend * 0.25} "
        f"{x} {bottom - bend}"
        f"C{x} {bottom - bend * 0.25} {x + serif * 0.45} {bottom} {x + serif} {bottom}"
        f"M{x} {top + bend}V{bottom - bend}"
    )


def icon(shadow=True):
    side = SIZE - 2 * MARGIN
    left, top, right, bottom = MARGIN, MARGIN, MARGIN + side, MARGIN + side
    binding = 258
    whole = shape(left, top, side, side)
    # How far the edges of the pages below the first one look out.
    step, pages = 15, 3
    first = shape(left, top - step * pages, side, side)
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}" '
        f'viewBox="0 0 {SIZE} {SIZE}">',
        "<defs>",
        gradient("paper", (0, "#FFF3B8", 1), (0.45, "#FFE483", 1), (1, "#FFD24D", 1)),
        gradient("binding", (0, "#4A7DFF", 1), (0.5, "#2A5BEB", 1), (1, "#1A45C4", 1)),
        gradient("fall", (0, "#7A5200", 0.34), (1, "#7A5200", 0)),
        gradient("shine", (0, "#FFFFFF", 0.55), (1, "#FFFFFF", 0)),
        f'<clipPath id="pad"><path d="{whole}"/></clipPath>',
        f'<clipPath id="page"><path d="{first}"/></clipPath>',
    ]
    if shadow:
        out.append(
            '<filter id="soft" x="-20%" y="-20%" width="140%" height="145%">'
            '<feGaussianBlur stdDeviation="14"/></filter>'
        )
    out.append("</defs>")
    if shadow:
        under = shape(left + 6, top + 16, side - 12, side - 4)
        out.append(f'<path d="{under}" fill="#3A2A00" opacity=".38" filter="url(#soft)"/>')
    out.append('<g clip-path="url(#pad)">')
    shades = ["#E2A92B", "#EDB93A", "#F7C947", "url(#paper)"]
    out.append(f'<path d="{whole}" fill="{shades[0]}"/>')
    for index in range(1, pages + 1):
        page = shape(left, top - step * index, side, side)
        out.append(f'<path d="{page}" fill="#9A6A00" opacity=".30" transform="translate(0 3)"/>')
        out.append(f'<path d="{page}" fill="{shades[index]}"/>')
    out.append('<g clip-path="url(#page)">')
    rows = "".join(f"M{left} {row}H{right}" for row in (456, 624, 792))
    out.append(
        f'<path d="{rows}" stroke="#5F92CC" stroke-opacity=".55" stroke-width="9"/>'
        f'<path d="M258 {binding}V{bottom}M288 {binding}V{bottom}" stroke="#E4574F" '
        'stroke-width="9"/>'
    )
    out.append("</g>")
    # The binding, where pages are torn off.
    dots = "".join(f"M{x} {binding + 38}h.01" for x in range(left + 26, right, 33))
    out.append(
        f'<path d="{dots}" stroke="#B07A00" stroke-opacity=".5" stroke-width="11" '
        'stroke-linecap="round"/>'
        f'<path d="M{left} {binding}H{right}v26H{left}z" fill="url(#fall)"/>'
        f'<path d="M{left} {top}H{right}V{binding}H{left}z" fill="url(#binding)"/>'
        f'<path d="M{left} {binding - 5}H{right}" stroke="#0F2F92" stroke-opacity=".55" '
        'stroke-width="10"/>'
        f'<path d="M{left} {binding - 42}H{right}" stroke="#FFFFFF" stroke-opacity=".34" '
        'stroke-width="5" stroke-dasharray="20 15"/>'
    )
    # What is written, and where it goes on.
    out.append(
        '<path d="M394 398H744M394 566H548M394 734H486" stroke="#1D2A4A" stroke-width="56" '
        'stroke-linecap="round"/>'
    )
    beam = cursor(690, 506, 814, 78)
    common = 'fill="none" stroke-linecap="round" stroke-linejoin="round"'
    out.append(
        f'<path d="{beam}" {common} stroke="#7A5200" stroke-opacity=".28" stroke-width="60" '
        'transform="translate(0 9)"/>'
        f'<path d="{beam}" {common} stroke="#FFF7D6" stroke-width="60"/>'
        f'<path d="{beam}" {common} stroke="#1F50DC" stroke-width="36"/>'
    )
    # Light from above.
    inner = shape(left + 3, top + 3, side - 6, side - 6, RADIUS - 3)
    out.append(f'<path d="{inner}" fill="none" stroke="url(#shine)" stroke-width="6"/>')
    out.append("</g></svg>")
    return "\n".join(out) + "\n"


def grid(size, radius, parts):
    """An icon drawn on the pixels of one size."""
    inset = size // 16
    side = size - 2 * inset
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
        f'viewBox="0 0 {size} {size}">',
        "<defs>",
        gradient("paper", (0, "#FFF0A6", 1), (1, "#FFD24D", 1)),
        gradient("binding", (0, "#4577FB", 1), (1, "#1D4ACB", 1)),
        f'<clipPath id="pad"><rect x="{inset}" y="{inset}" width="{side}" height="{side}" '
        f'rx="{radius}"/></clipPath>',
        "</defs>",
        f'<g clip-path="url(#pad)"><path d="M0 0h{size}v{size}H0z" fill="url(#paper)"/>',
    ]
    for color, x, y, width, height in parts:
        out.append(f'<path d="M{x} {y}h{width}v{height}h{-width}z" fill="{color}"/>')
    out.append("</g></svg>")
    return "\n".join(out) + "\n"


INK, BLUE, RED, RULE, LIGHT, EDGE = (
    "#1D2A4A",
    "#1F50DC",
    "#EA6A5E",
    "#A9BBA4",
    "#FFF7D6",
    "#DFA52A",
)


def icon_16():
    return grid(
        16,
        3.4,
        [
            (EDGE, 1, 14, 14, 1),
            (RED, 4, 5, 1, 9),
            ("url(#binding)", 1, 1, 14, 4),
            (INK, 6, 7, 6, 1),
            (BLUE, 8, 9, 2, 1),
            (BLUE, 11, 9, 2, 1),
            (BLUE, 10, 9, 1, 4),
            (BLUE, 8, 12, 5, 1),
        ],
    )


def icon_32():
    return grid(
        32,
        6.6,
        [
            (EDGE, 2, 29, 28, 1),
            (RULE, 2, 16, 28, 1),
            (RULE, 2, 22, 28, 1),
            (RED, 7, 9, 1, 20),
            (RED, 9, 9, 1, 20),
            ("url(#binding)", 2, 2, 28, 7),
            ("#163DAE", 2, 8, 28, 1),
            (INK, 12, 12, 11, 2),
            (INK, 12, 18, 4, 2),
            (LIGHT, 17, 15, 9, 4),
            (LIGHT, 20, 15, 3, 12),
            (LIGHT, 17, 23, 9, 4),
            (BLUE, 18, 16, 7, 2),
            (BLUE, 20, 16, 3, 10),
            (BLUE, 18, 24, 7, 2),
        ],
    )


if __name__ == "__main__":
    (HERE / "pad.svg").write_text(icon())
    (HERE / "pad-16.svg").write_text(icon_16())
    (HERE / "pad-32.svg").write_text(icon_32())
    logo = HERE.parent.parent / "crates" / "pad" / "assets" / "logo.svg"
    logo.write_text(icon(shadow=False))
