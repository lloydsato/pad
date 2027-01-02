#!/usr/bin/env python3
"""Draws what is behind the icons in the disk image: a page of a writing pad.

Needs `rsvg-convert` and the font Inter. The two pictures are kept in the
repository, so that building OpenPad++ needs neither.
"""

import subprocess
from pathlib import Path

HERE = Path(__file__).parent
WIDTH, HEIGHT = 640, 400

# The names under the icons are written on the sixth line.
lines = "".join(f"M0 {y + 0.5}H{WIDTH}" for y in range(98, HEIGHT, 38))
picture = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}">
<defs>
<linearGradient id="paper" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#FFFFFF"/><stop offset="1" stop-color="#F1F5FD"/>
</linearGradient>
<linearGradient id="binding" x1="0" y1="0" x2="1" y2="0">
<stop offset="0" stop-color="#3C3FCB"/><stop offset=".5" stop-color="#2158D9"/>
<stop offset="1" stop-color="#0076FE"/>
</linearGradient>
<linearGradient id="night" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#191E29" stop-opacity=".9"/>
<stop offset="1" stop-color="#191E29" stop-opacity=".15"/>
</linearGradient>
<linearGradient id="fall" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#1A2A5A" stop-opacity=".18"/>
<stop offset="1" stop-color="#1A2A5A" stop-opacity="0"/>
</linearGradient>
</defs>
<path d="M0 0h{WIDTH}v{HEIGHT}H0z" fill="url(#paper)"/>
<path d="{lines}" stroke="#3E7BE0" stroke-opacity=".17"/>
<path d="M44.5 30V{HEIGHT}M48.5 30V{HEIGHT}" stroke="#E4574F" stroke-opacity=".35"/>
<path d="M0 22h{WIDTH}v8H0z" fill="url(#fall)"/>
<path d="M0 0h{WIDTH}v22H0z" fill="url(#binding)"/>
<path d="M0 0h{WIDTH}v22H0z" fill="url(#night)"/>
<path d="M0 15.5H{WIDTH}" stroke="#FFFFFF" stroke-opacity=".35" stroke-dasharray="6 5"/>
<text x="{WIDTH / 2}" y="92" text-anchor="middle" font-family="Inter" font-size="19"
font-weight="600" fill="#1B2433">Drag OpenPad++ into your applications</text>
<g fill="none" stroke="#1763EA" stroke-width="7" stroke-linecap="round" stroke-linejoin="round">
<path d="M272 200C296 190 332 188 364 198"/><path d="M350 180L368 199L345 212"/>
</g>
</svg>
"""

for name, scale in (("image.png", 1), ("image@2x.png", 2)):
    command = ["rsvg-convert", "-w", str(WIDTH * scale), "-o", HERE / name]
    subprocess.run(command, input=picture.encode(), check=True)
