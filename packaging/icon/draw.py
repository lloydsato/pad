#!/usr/bin/env python3
"""Draws the icon of OpenPad++: the nib of a fountain pen between two braces.

Writes `openpad.svg`, and the same as the logo that is shown inside of the app.
`build.py` makes the files for each system out of `icon(..)`, which fits the
drawing onto the pixels of small sizes.
"""

from pathlib import Path

HERE = Path(__file__).parent
# Everything below is drawn on this many pixels, with as much room around the
# body of the icon as macOS wants.
SIZE, MARGIN = 1024, 100
SIDE = SIZE - 2 * MARGIN

WHITE, LIGHT, DEEP = "#FFFFFF", "#A6D8FD", "#90B2FD"


def numbers(*values):
    return " ".join(f"{value:.2f}".rstrip("0").rstrip(".") for value in values)


# Corners as on macOS: they begin to turn long before a quarter circle would, and
# get tighter little by little. The places are this far from both of their sides.
CORNER = [
    (290, 0),
    *((197.3, 0), (153.1, 0), (116.6, 12.7)),
    *((69.3, 29.2), (29.2, 69.3), (12.7, 116.6)),
    *((0, 153.1), (0, 197.3), (0, 290)),
]


def body(lower=0):
    """The outline of the icon."""
    near, far = MARGIN, SIZE - MARGIN
    top, bottom = near + lower, far + lower
    turns = [
        lambda along, down: (far - along, top + down),
        lambda along, down: (far - down, bottom - along),
        lambda along, down: (near + along, bottom - down),
        lambda along, down: (near + down, top + along),
    ]
    out = []
    for turn in turns:
        start, *places = [turn(*place) for place in CORNER]
        out += [start, *(tuple(places[index : index + 3]) for index in (0, 3, 6))]
    return out


# The symbol. Both braces are the same, and so are both halves of each, so that
# only one quarter of them is written down, and one half of the nib.
#
# A line is a list of places. Three of them together are a curve: two handles,
# and where it ends.

MIDDLE, WAIST = 512, 512.75


def mirrored(line, x=None, y=None):
    """A line on the other side of the middle (x) or of the waist (y)."""

    def other(part):
        if isinstance(part[0], tuple):
            return tuple(other(place) for place in part)
        return (
            part[0] if x is None else 2 * x - part[0],
            part[1] if y is None else 2 * y - part[1],
        )

    return [other(part) for part in line]


def end(part):
    return part[-1] if isinstance(part[0], tuple) else part


def backwards(line):
    """The same line, from its end to its beginning."""
    out = [end(line[-1])]
    for before, part in zip(line[-2::-1], line[:0:-1]):
        is_curve = isinstance(part[0], tuple)
        out.append((part[1], part[0], end(before)) if is_curve else end(before))
    return out


def path(places, *lines):
    """What is inside of lines, each of which goes on where the last one ends."""
    at, out = None, []
    for part in (part for line in lines for part in line):
        if end(part) == at:
            continue
        at = end(part)
        if isinstance(part[0], tuple):
            out.append("C" + " ".join(numbers(*places(*place)) for place in part))
        else:
            out.append(("L" if out else "M") + numbers(*places(*part)))
    return "".join(out) + "Z"


# The left brace, from the waist up to the end and back: its outside, the edge of
# its front, and the edge of its side, which lies behind that.
BRACE_BACK = [
    (210.1, WAIST),
    (210.1, 493.8),
    ((210.1, 489.6), (213.5, 486.1), (217.7, 485.75)),
    ((244.5, 483.5), (265.6, 468.6), (265.6, 425.4)),
    (265.6, 377.3),
    ((265.6, 290), (337.4, 284.4), (352.4, 284.4)),
    (358.2, 284.4),
    ((360.7, 284.4), (362.3, 285.1), (364, 286.9)),
    (365.1, 288),
]
BRACE_FRONT = [
    (365.1, 288),
    (365.1, 322.9),
    ((365.1, 327), (361.7, 330.4), (357.5, 330.4)),
    ((312.8, 330.4), (312.5, 366.9), (312.5, 383.1)),
    (312.5, 427.3),
    ((312.5, 468), (299.6, 493.3), (272.6, 508.4)),
    ((270.9, 509.4), (269.8, 511), (269.8, WAIST)),
]
BRACE_SIDE = [
    (364.6, 287.5),
    (370.3, 293.4),
    ((372.2, 295.4), (373, 297.6), (373, 300.6)),
    (373, 331.2),
    ((373, 335.5), (369.5, 339), (365.2, 339)),
    ((321.2, 339), (321.7, 374.7), (321.7, 391.3)),
    (321.7, 430),
    ((321.7, 466), (312.6, 491.1), (284.4, 509)),
    ((282.8, 510), (282, 511.4), (282, WAIST)),
]
# A side goes on for a little below what is in front of it, which leaves no gap.
BRACE_BELOW = [
    (264, WAIST),
    (287, 486),
    (300, 460),
    (305, 430),
    (306, 362),
    (316, 340),
    (334, 326),
    (352, 324),
    (359, 318),
    (359, 301),
]

# The left half of the nib, from the slit over the tip down to the bottom.
NIB = [
    (505.5, 292.6),
    ((505.5, 288), (502.5, 284.6), (497.9, 284.6)),
    (495.4, 284.6),
    ((491.2, 284.6), (488.7, 287.6), (487.2, 294.2)),
    ((465.1, 371.1), (441.9, 423.1), (394.3, 497)),
    ((390.9, 502.4), (391.8, 508.2), (394.8, 513)),
    ((430, 566), (447.5, 604), (456.9, 662.4)),
    ((457.6, 667), (460.4, 669.6), (464.6, 669.6)),
    (MIDDLE, 669.6),
]
NIB_SIDE = [
    (393.4, 498.4),
    (385.4, 510.9),
    ((382.1, 516), (380.1, 520.8), (383, 526.8)),
    ((426, 609), (425, 629), (430.8, 661)),
    ((431.6, 666), (435, 669.6), (439.6, 669.6)),
    (464.8, 669.6),
    (468, 655),
    (461, 625),
    (446, 585),
    (426, 548),
    (406, 517),
    (402, 503),
]
# The left half of the hole in it, from the slit down.
HOLE = [
    (505.5, 459.4),
    ((505.5, 467.4), (502.1, 473.3), (497.3, 479.6)),
    (482.4, 499.1),
    ((474.8, 509), (474.8, 512.9), (481.8, 521.5)),
    (502.4, 546.9),
    ((505.5, 550.7), (508.2, 554.3), (MIDDLE, 554.3)),
]
HOLE_SIDE = [
    (505.5, 456),
    (505.5, 471.9),
    ((505.5, 477.6), (503.6, 480.4), (500.2, 484.8)),
    (486.5, 502.5),
    ((476.6, 515.1), (476.6, 514.6), (482.4, 521.6)),
    (474, 512),
    (477, 497),
    (492, 477),
    (500, 460),
]

# What holds the nib.
BAR_SIDE = [
    (466, 684.3),
    (438.6, 684.3),
    ((434.6, 684.3), (431.3, 687.6), (431.3, 691.6)),
    (431.3, 732.3),
    ((431.3, 736.3), (434.6, 739.6), (438.6, 739.6)),
    (466, 739.6),
    (472, 712),
]
BAR = [
    (MIDDLE, 684.3),
    (464.5, 684.3),
    ((460.6, 684.3), (457.5, 687.4), (457.5, 691.3)),
    (457.5, 732.6),
    ((457.5, 736.5), (460.6, 739.6), (464.5, 739.6)),
    (MIDDLE, 739.6),
]


def symbol(places):
    """The path of each color, the ones behind first."""
    below = lambda line: mirrored(line, y=WAIST)
    right = lambda line: mirrored(line, x=MIDDLE)
    both = lambda *lines: path(places, *lines) + path(places, *(right(line) for line in lines))
    side = (
        BRACE_SIDE,
        backwards(below(BRACE_SIDE)),
        backwards(below(BRACE_BELOW)),
        BRACE_BELOW,
    )
    front = (BRACE_BACK, BRACE_FRONT, backwards(below(BRACE_FRONT)), backwards(below(BRACE_BACK)))
    nib = path(places, NIB, backwards(right(NIB)), right(HOLE), backwards(HOLE))
    bar = path(places, BAR, backwards(right(BAR)))
    return [
        (LIGHT, both(*side) + both(NIB_SIDE) + both(BAR_SIDE)),
        (DEEP, both(HOLE_SIDE)),
        (WHITE, both(*front) + nib + bar),
    ]


# Small icons. Their symbol is a little larger, and its edges are moved to where
# one pixel ends and the next one begins, which keeps them sharp.


def scaled(pairs, value):
    """Where a value goes, if it is known where some others go."""
    index = 1
    while index < len(pairs) - 1 and value > pairs[index][0]:
        index += 1
    (a, to_a), (b, to_b) = pairs[index - 1], pairs[index]
    return to_a + (value - a) * (to_b - to_a) / (b - a)


class Places:
    """Where the places of the drawing are in an icon of some size, whose body
    begins `margin` pixels from its edges."""

    def __init__(self, size, margin):
        self.size, self.margin = size, margin
        self.scale = (size - 2 * margin) / SIDE
        across, down = {}, {}
        if size < 64:
            across, down = self.tiny() if size == 16 else self.sharp()
        ends = {MARGIN: margin, SIZE - MARGIN: size - margin}
        others = {SIZE - value: size - to for value, to in across.items()}
        self.across = sorted({**ends, **across, **others}.items())
        self.down = sorted({**ends, **down}.items())

    def __call__(self, x, y):
        return (scaled(self.across, x), scaled(self.down, y))

    def sharp(self):
        middle = self.size / 2
        scale = self.scale * (1 + 0.16 * min((64 - self.size) / 32, 1))
        whole = lambda length: max(round(length * scale), 1)
        # From the left to the middle: a brace, the nib, its slit.
        stem = round(middle - 246.4 * scale)
        inner = stem + whole(46.9)
        slit = max(6.5 * scale, 0.5)
        across = {
            210.1: stem - max(55.5 * scale, 1),
            265.6: stem,
            312.5: inner,
            321.7: inner + 11 * scale,
            365.1: inner + 52.6 * scale,
            373: inner + 62.1 * scale,
            381: middle - 131 * scale,
            392: middle - 120 * scale,
            431.3: middle - 80.7 * scale,
            457.5: middle - 54.5 * scale,
            476.6: middle - max(35.4 * scale, slit + 0.8),
            505.5: middle - slit,
        }
        # From the top down.
        top = round(middle - 228.4 * scale)
        bottom = self.size - top
        bar = bottom - whole(55.3)
        arm = max(whole(54.3) / 2, 1)
        down = {
            284.4: top,
            330.4: top + whole(46),
            339: top + whole(46) + 8.6 * scale,
            459.4: middle - 53.4 * scale,
            485.6: middle - arm,
            512.75: middle,
            539.9: middle + arm,
            554.3: middle + max(41.5 * scale, 1.5),
            669.6: bar - whole(14.7),
            684.3: bar,
            740.4: bottom,
        }
        return across, down

    def tiny(self):
        """Only for the braces. The nib has an outline of its own."""
        top = self.margin + 3
        across = {210.1: 2 if self.margin else 1.8, 265.6: 3, 312.5: 4, 365.1: 5}
        down = {
            284.4: top,
            330.4: top + 1,
            485.6: 7.3,
            512.75: 8,
            539.9: 8.7,
            740.4: 16 - top,
        }
        return across, down


# What is in the middle of the ground, and a little white.
TINY_HOLE = "#6175A0"


def tiny_symbol(places):
    """Of the symbol, 16 pixels only show the braces, and a nib without a slit."""
    below = lambda line: backwards(mirrored(line, y=WAIST))
    brace = (BRACE_BACK, BRACE_FRONT, below(BRACE_FRONT), below(BRACE_BACK))
    right = (mirrored(line, x=MIDDLE) for line in brace)
    top = places.margin + 3
    half = [
        *((8, top - 0.8), (7.4, top - 0.8), (7, top + 0.7), (5.5, 7.6)),
        ((5.43, 8.13), (5.47, 8.6), (5.6, 9)),
        *((7, 16 - top), (8, 16 - top)),
    ]
    nib = path(lambda x, y: (x, y), half, backwards(mirrored(half, x=8)))
    return [
        (WHITE, path(places, *brace) + path(places, *right) + nib),
        (TINY_HOLE, "M7 7H9V9H7Z"),
    ]


# The ground: blue that gets brighter to the right, the night that lies on it and
# gets thinner from the top to the bottom, and a little light at the upper right.
DAY = ["#3C3FCB", "#3847D1", "#2158D9", "#0870F6", "#0076FE"]
NIGHT = ["#191E29", "#191E23", "#1B2637", "#34292E"]
VEIL = [1, 0.996, 0.957, 0.887, 0.764, 0.616, 0.45, 0.269, 0.107, 0.023, 0]
TOP, BOTTOM, TILT = 90, 900, 0.0106
GLOW, GLOW_PLACE, GLOW_SIZE = "#5992FF", (930, 338), 501


def between(values, at):
    """A value on a smooth curve through others, from nought to one."""
    last = len(values) - 1
    index = min(int(at * last), last - 1)
    t = at * last - index
    a, b, c, d = (values[min(max(index + step, 0), last)] for step in (-1, 0, 1, 2))
    return (
        (2 * t**3 - 3 * t**2 + 1) * b
        + (t**3 - 2 * t**2 + t) * (c - a) / 2
        + (3 * t**2 - 2 * t**3) * c
        + (t**3 - t**2) * (d - b) / 2
    )


def color(names, at):
    parts = [[int(name[i : i + 2], 16) for name in names] for i in (1, 3, 5)]
    return "#" + "".join(f"{round(min(max(between(part, at), 0), 255)):02X}" for part in parts)


def stops(number, color_at, much_at=lambda at: 1):
    out = []
    for index in range(number):
        at = index / (number - 1)
        much = min(max(much_at(at), 0), 1)
        opacity = "" if much == 1 else f' stop-opacity="{much:.3g}"'
        out.append(f'<stop offset="{at:.4g}" stop-color="{color_at(at)}"{opacity}/>')
    return "".join(out)


def ground(places):
    """The gradients that lie on each other, the ones behind first."""
    at = lambda value: f"{places.margin + (value - MARGIN) * places.scale:.5g}"
    linear = lambda name, x1, y1, x2, y2, parts: (
        f'<linearGradient id="{name}" gradientUnits="userSpaceOnUse" x1="{at(x1)}" y1="{at(y1)}" '
        f'x2="{at(x2)}" y2="{at(y2)}">{parts}</linearGradient>'
    )
    across = lambda y: MIDDLE + (y - MIDDLE) * TILT
    x, y = GLOW_PLACE
    return [
        linear("day", MARGIN, MARGIN, SIZE - MARGIN, MARGIN, stops(17, lambda at: color(DAY, at))),
        linear(
            "night",
            *(across(TOP), TOP, across(BOTTOM), BOTTOM),
            stops(31, lambda at: color(NIGHT, at), lambda at: between(VEIL, at)),
        ),
        f'<radialGradient id="glow" gradientUnits="userSpaceOnUse" cx="{at(x)}" cy="{at(y)}" '
        f'r="{GLOW_SIZE * places.scale:.5g}"><stop offset="0" stop-color="{GLOW}" stop-opacity=".09"/>'
        f'<stop offset="1" stop-color="{GLOW}" stop-opacity="0"/></radialGradient>',
    ]


def icon(size=SIZE, margin=None, shadow=False):
    """The icon for one size. Without a margin it gets as much as on macOS."""
    places = Places(size, MARGIN * size / SIZE if margin is None else margin)
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
        f'viewBox="0 0 {size} {size}">',
        "<defs>",
        *ground(places),
    ]
    if shadow:
        out.append(
            '<filter id="soft" x="-20%" y="-20%" width="140%" height="140%">'
            f'<feGaussianBlur stdDeviation="{numbers(14 * places.scale)}"/></filter>'
        )
    out.append("</defs>")
    if shadow:
        under = path(places, body(lower=12))
        out.append(f'<path d="{under}" opacity=".3" filter="url(#soft)"/>')
    outline = path(places, body())
    out += [f'<path d="{outline}" fill="url(#{name})"/>' for name in ("day", "night", "glow")]
    parts = tiny_symbol(places) if size == 16 else symbol(places)
    out += [f'<path d="{line}" fill="{paint}"/>' for paint, line in parts]
    return "\n".join(out) + "\n</svg>\n"


def main():
    logo = HERE.parent.parent / "crates" / "openpad" / "assets" / "logo.svg"
    for file in (HERE / "openpad.svg", logo):
        file.write_text(icon())


if __name__ == "__main__":
    main()
