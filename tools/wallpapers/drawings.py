"""Flat vector pictures for the still wallpapers, drawn as SVG for one screen shape.

Each function takes the canvas width and height and returns an SVG document.
Shapes are placed around the enzimOS mark, whose centre and size
`make-wallpapers.py` shares through `mark_spot`. Seeds are fixed.
"""

from __future__ import annotations

import math
import random

MARK_SIZE, MARK_MARGIN = 0.03, 0.05


def mark_spot(w, h, corner="br"):
    """Centre of the corner mark."""
    inset = (MARK_MARGIN + MARK_SIZE / 2) * h
    return (w - inset if corner == "br" else inset), h - inset


def document(w, h, body, defs=""):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" '
            f'viewBox="0 0 {w} {h}"><defs>{defs}</defs>{body}</svg>')


def gradient(name, stops, x2=0.0, y2=1.0):
    marks = "".join(f'<stop offset="{at}" stop-color="{color}"/>' for at, color in stops)
    return f'<linearGradient id="{name}" x1="0" y1="0" x2="{x2}" y2="{y2}">{marks}</linearGradient>'


def backdrop(w, h, fill):
    return f'<rect width="{w}" height="{h}" fill="{fill}"/>'


# Lemons
LEAF = ('<path d="M0 0C28-46 88-52 128-20C98 26 36 34 0 0Z" fill="{fill}"/>'
        '<path d="M8-2Q60-26 112-19" stroke="{vein}" stroke-width="4" fill="none" stroke-linecap="round"/>')
LEAVES = ('<g transform="translate(-6 -62) rotate(-24)">' + LEAF.format(fill="#5fa777", vein="#3f875c") + "</g>"
          '<g transform="translate(-4 -62) rotate(200) scale(.8 -.8)">' + LEAF.format(fill="#83bf8c", vein="#5fa777")
          + "</g>")
WHOLE = ('<path d="M-2-72C40-72 66-36 66 2C66 40 30 66 14 74Q0 92-14 74C-34 66-68 40-68 2C-68-36-44-72-2-72Z" '
         'fill="#ffd64a"/><path d="M-44 6C-44-24-28-46-8-52" stroke="#fff0ad" stroke-width="10" fill="none" '
         'stroke-linecap="round"/>')
SLICE = '<circle r="68" fill="#ffd64a"/><circle r="57" fill="#fffbe0"/>' + "".join(
    f'<path d="M0-11L-13-44Q0-54 13-44Z" fill="#ffe477" stroke="#ffe477" stroke-width="6" '
    f'stroke-linejoin="round" transform="rotate({turn * 45})"/>' for turn in range(8))


def lemons(w, h):
    """Whole and sliced lemons in staggered rows; the mark takes one fruit's place."""
    rng = random.Random(4)
    scale = min(w / 1500, h / 1440)
    step, row_step = 250 * scale, 230 * scale
    mark_x, mark_y = mark_spot(w, h)
    # Count rows and columns back from the mark so that it falls on the lattice.
    rows, columns = math.ceil(mark_y / row_step) + 1, math.ceil(mark_x / step) + 1
    body = backdrop(w, h, "#dff0f5")
    for row in range(-1, rows + 1):
        for column in range(-1, columns + 1):
            x = mark_x + (row % 2 / 2 - column) * step + rng.uniform(-22, 22) * scale
            y = mark_y - row * row_step + rng.uniform(-22, 22) * scale
            turn, size = rng.uniform(-50, 50), scale * rng.uniform(0.82, 1.02)
            if row == column == 0:
                continue
            fruit = WHOLE if (column * 2 + row * 3) % 5 else SLICE
            body += (f'<g transform="translate({x:.0f} {y:.0f}) rotate({turn:.0f}) scale({size:.3f})">'
                     f"{LEAVES}{fruit}</g>")
    return document(w, h, body)


# Retro
def retro(w, h):
    """Seven rings rising from the lower right; the mark sits on the plain paper at the left."""
    colors = ["#f4b860", "#ee8434", "#d9532c", "#8f3b3b", "#2f6f73", "#7fb5a6", "#f7e6c4"]
    radius = min(w * 0.62, h * 0.98)
    body = backdrop(w, h, "#f7e6c4")
    for ring, color in enumerate(colors):
        body += f'<circle cx="{0.8 * w:.0f}" cy="{h}" r="{radius * (1 - ring / 8):.0f}" fill="{color}"/>'
    return document(w, h, body)


# Lagoon and Silk
def waves(w, h, sky, colors):
    """Nine translucent sheets, each ending higher at the right than at the left."""
    defs = gradient("sky", ((0, sky[0]), (1, sky[1])), x2=1)
    body = backdrop(w, h, "url(#sky)")
    # The steeper portrait waves start lower so that none crosses the mark.
    top = 0.16 if w > h else 0.205
    for i in range(9):
        y = top + 0.095 * i
        ends = (0, colors[i % len(colors)]), (1, colors[(i + 1) % len(colors)])
        defs += gradient(f"sheet{i}", ends, x2=1, y2=0.2)
        crest = (f"M0 {(y + 0.2) * h:.0f}C{0.28 * w:.0f} {(y - 0.16 + 0.02 * i) * h:.0f} "
                 f"{0.5 * w:.0f} {(y + 0.36) * h:.0f} {w} {(y - 0.06) * h:.0f}")
        body += (f'<path d="{crest}V{h}H0Z" fill="url(#sheet{i})" opacity=".62"/>'
                 f'<path d="{crest}" fill="none" stroke="#fff" stroke-opacity=".35" stroke-width="{h / 900:.1f}"/>')
    return document(w, h, body, defs)


def lagoon(w, h):
    return waves(w, h, ("#e2fbff", "#d6f0ff"), ("#a8ecec", "#7fdbe3", "#5cc4df", "#66a9e6", "#8fc3f3"))


def silk(w, h):
    return waves(w, h, ("#ffe3ef", "#e4ddff"), ("#ffb9d2", "#f79ac0", "#c79bf0", "#9d8cf0", "#7a86ee"))


# Tulips
CLOUD = ('<ellipse rx="150" ry="26"/><circle cx="-50" cy="-20" r="44"/>'
         '<circle cx="18" cy="-34" r="58"/><circle cx="80" cy="-12" r="36"/>')


def far_hills(w, h):
    """A low, smooth line of hills, closed at the bottom."""
    rng = random.Random(8)
    parts = [(rng.uniform(0.4, 1.6), rng.uniform(0, 6.28), rng.uniform(0.4, 1)) for _ in range(5)]
    points = []
    for i in range(121):
        x = i / 120
        swing = sum(a * math.sin(q * (n + 1) * x * w / h * 1.3 + p) for n, (q, p, a) in enumerate(parts))
        points.append(f"{x * w:.1f} {(0.375 + 0.012 * swing / 5 * 1.6) * h:.1f}")
    return f'<path d="M{" ".join(points)}V{h}H0Z" fill="#a7cfae"/>'


def tulips(w, h):
    """Rows of flowers running to one point on the horizon under a light sky."""
    colors = ["#ff6f7d", "#ffd15c", "#ff9bbf", "#fff0e4", "#ff8a4c", "#e4507e"]
    horizon, filled = 0.4 * h, 0.74
    near, far = 0.184 * max(w, 0.9 * h), 0.0065 * w
    # Move the vanishing point, normally at 0.62 of the width, until the mark
    # is centred on the plain part of the nearest row.
    mark_x, mark_y = mark_spot(w, h)
    spacing = far + (near - far) * (mark_y - horizon) / (h - horizon)
    plain = 0.555
    vanish = mark_x - (round((mark_x - 0.62 * w) / spacing - plain) + plain) * spacing
    cloud = min(h / 1440, w / 1400)
    body = backdrop(w, h, "url(#sky)")
    for x, y, size in ((0.2, 0.14, 1), (0.62, 0.1, 1.3), (0.88, 0.22, 0.8)):
        body += (f'<g transform="translate({x * w:.0f} {y * h:.0f}) scale({size * cloud:.3f})" '
                 f'fill="#fff" opacity=".85">{CLOUD}</g>')
    body += far_hills(w, h)
    body += f'<rect y="{horizon}" width="{w}" height="{h - horizon}" fill="#5fae6b"/>'
    for row in range(-26, 26):
        x0, x1 = vanish + row * far, vanish + (row + filled) * far
        x2, x3 = vanish + (row + filled) * near, vanish + row * near
        middle = (x0 + x1) / 2
        body += (f'<path d="M{x0:.1f} {horizon}L{x1:.1f} {horizon}L{x2:.0f} {h}L{x3:.0f} {h}Z" '
                 f'fill="{colors[row % 6]}"/>'
                 f'<path d="M{middle:.1f} {horizon}L{(x3 + x2) / 2:.0f} {h}L{x3 * 0.75 + x2 * 0.25:.0f} {h}Z" '
                 f'fill="#fff" opacity=".16"/>')
    return document(w, h, body, gradient("sky", ((0, "#9ed4ff"), (1, "#e9f6ff"))))
