"""Wallpapers that change from desktop to desktop and start again after six.

A panorama is one picture six screens wide whose right end meets its left end.
A series keeps the layout and changes the motif. Each function takes the canvas
size and the desktop, 0 to 5, and returns that desktop's SVG, or its pixels for
Atoll. Geometry is laid
out on the whole strip, so neighbouring desktops meet without a visible edge.
"""

from __future__ import annotations

import math
import random

import numpy as np
from PIL import Image, ImageFilter

from drawings import LEAVES, SLICE, WHOLE, document, mark_spot

DESKTOPS = 6


def mix(a, b, t):
    """Blend two hex colours."""
    pairs = ((int(a[i:i + 2], 16), int(b[i:i + 2], 16)) for i in (1, 3, 5))
    return "#" + "".join(f"{round(x + (y - x) * t):02x}" for x, y in pairs)


def loop_gradient(name, stops, w, h, tilt, desktop):
    """Left to right over the whole strip, repeating, and tilted without breaking the loop.

    `stops` are (position in desktops, colour) from 0 to 6.
    """
    length = DESKTOPS / (1 / w ** 2 + (tilt / h) ** 2)
    x1 = -desktop * w
    marks = "".join(f'<stop offset="{at / DESKTOPS:.4f}" stop-color="{color}"/>' for at, color in stops)
    return (f'<linearGradient id="{name}" gradientUnits="userSpaceOnUse" spreadMethod="repeat" x1="{x1}" y1="0" '
            f'x2="{x1 + length / w:.2f}" y2="{length * tilt / h:.2f}">{marks}</linearGradient>')


# Lagoon and Silk
# Height and slope of the topmost sheet along the strip, in screen heights and
# heights per desktop, and how far each further sheet spreads or closes up.
# The first span is the single-desktop picture.
CRESTS = ((1.0, -0.06, -0.84, 0.0), (1.27, -0.16, 0.0, 0.016), (1.86, 0.075, 0.62, -0.004), (2.24, 0.2, 0.0, -0.03),
          (2.8, 0.0, -0.62, 0.008), (3.17, -0.12, 0.0, 0.02), (3.62, 0.06, 0.56, 0.006), (4.1, 0.19, 0.0, -0.022),
          (4.62, 0.02, -0.55, 0.01), (5.06, -0.1, 0.0, 0.018), (5.56, 0.09, 0.84, 0.004), (6.0, 0.2, -1.286, 0.0))


def sheet_curve(i, w, h):
    """Bezier spans of sheet `i` from desktop 0 to 6, as (start, control, control, end)."""
    y = 0.16 + 0.095 * i
    spans = [((0, y + 0.2), (0.28, y - 0.16 + 0.02 * i), (0.5, y + 0.36), (1, y - 0.06))]
    for (x0, v0, s0, spread0), (x1, v1, s1, spread1) in zip(CRESTS, CRESTS[1:]):
        third = (x1 - x0) / 3
        v0, v1 = v0 + spread0 * (i - 4), v1 + spread1 * (i - 4)
        if x1 == DESKTOPS:
            s1 = (0.02 * i - 0.36) / 0.28
        spans.append(((x0, y + v0), (x0 + third, y + v0 + s0 * third), (x1 - third, y + v1 - s1 * third), (x1, y + v1)))
    return [tuple((px * w, py * h) for px, py in span) for span in spans]


def waves(w, h, desktop, skies, palettes):
    """Nine translucent sheets. `palettes` are (position, colours) along the strip."""
    defs = loop_gradient("sky", skies, w, h, 0, desktop)
    body = f'<rect width="{w}" height="{h}" fill="url(#sky)"/>'
    for i in range(9):
        stops = [(at, colors[(i + step) % len(colors)]) for at, step, colors in palettes]
        defs += loop_gradient(f"sheet{i}", stops, w, h, 0.12, desktop)
        crest = ""
        for turn in (-1, 0, 1):
            for span in sheet_curve(i, w, h):
                points = [(x + (turn * DESKTOPS - desktop) * w, y) for x, y in span]
                if points[3][0] < -w or points[0][0] > 2 * w:
                    continue
                if not crest:
                    left = points[0][0]
                    crest = f"M{points[0][0]:.1f} {points[0][1]:.1f}"
                crest += "C" + " ".join(f"{x:.1f} {y:.1f}" for x, y in points[1:])
                right = points[3][0]
        body += (f'<path d="{crest}L{right:.1f} {2 * h}L{left:.1f} {2 * h}Z" fill="url(#sheet{i})" opacity=".62"/>'
                 f'<path d="{crest}" fill="none" stroke="#fff" stroke-opacity=".35" stroke-width="{h / 900:.1f}"/>')
    return document(w, h, body, defs)


LAGOON = ("#a8ecec", "#7fdbe3", "#5cc4df", "#66a9e6", "#8fc3f3")
DEEP = ("#7cc0f2", "#4f9be6", "#3f7ddb", "#5a72d8", "#6fa6ee")
DUSK = ("#a9b8f8", "#8b9df0", "#6f84e6", "#7d76de", "#9a9df2")
BAY = ("#8fd6f0", "#5dbce2", "#3c9fd2", "#3a8fc4", "#6cc3dc")
JADE = ("#b6f0d6", "#84e0c2", "#4fcbb2", "#3fb3b8", "#7fd8cf")


def lagoon(w, h, desktop):
    skies = ((0, "#e2fbff"), (1, "#d6f0ff"), (2, "#cfe4ff"), (3, "#dedfff"), (4, "#d5efff"), (5, "#def9ee"),
             (6, "#e2fbff"))
    return waves(w, h, desktop, skies,
                 ((0, 0, LAGOON), (1, 1, LAGOON), (2, 1, DEEP), (3, 1, DUSK), (4, 0, BAY), (5, 0, JADE),
                  (6, 0, LAGOON)))


SILK = ("#ffb9d2", "#f79ac0", "#c79bf0", "#9d8cf0", "#7a86ee")
ROSE = ("#f9a8d4", "#f58ac4", "#e88be0", "#f7a1c8", "#f27fb8")
CORAL = ("#ffd0a6", "#ffae94", "#ff8f9c", "#f47fb4", "#ffb38a")
HONEY = ("#ffe3a3", "#ffcf87", "#ffb37e", "#ff9d8c", "#ffc79a")
IRIS = ("#c4b5ff", "#9f9af7", "#7d8df2", "#6aa5f2", "#a88df0")


def silk(w, h, desktop):
    skies = ((0, "#ffe3ef"), (1, "#e4ddff"), (1.5, "#fbe0ee"), (2, "#ffead8"), (3, "#fff3d6"), (4, "#fde2ec"),
             (5, "#dfe3ff"), (6, "#ffe3ef"))
    return waves(w, h, desktop, skies,
                 ((0, 0, SILK), (1, 1, SILK), (1.45, 1, ROSE), (2, 1, CORAL), (3, 1, HONEY), (4, 1, ROSE), (5, 1, IRIS),
                  (6, 0, SILK)))


# Retro
PAPER = "#f7e6c4"
WARM = ("#f4b860", "#ee8434", "#d9532c", "#8f3b3b", "#2f6f73", "#7fb5a6", PAPER)
COOL = ("#7fb5a6", "#2f6f73", "#1f4a5c", "#8f3b3b", "#d9532c", "#f4b860", PAPER)
SUN = ("#8f3b3b", "#d9532c", "#ee8434", "#f4b860", "#f8d48f", "#ee8434", "#d9532c")
SEA = ("#2f6f73", "#7fb5a6", "#f4b860", "#ee8434", "#d9532c", "#8f3b3b", PAPER)
NIGHT = ("#1f4a5c", "#2f6f73", "#7fb5a6", "#f8d48f", "#f4b860", "#ee8434", PAPER)
CLAY = ("#d9532c", "#ee8434", "#f8d48f", "#7fb5a6", "#2f6f73", "#1f4a5c", PAPER)


def retro(w, h, desktop):
    """Ringed arches standing on the lower edge and hanging from the upper one."""
    unit = min(w * 0.633, h)
    # An upright screen leaves room for larger hanging arches.
    drop = unit * (1.5 if h > w else 1)
    arches = ((0.8, h, 0.98, WARM), (1.93, 0, 0.62, COOL), (2.72, h, 0.82, SUN), (3.62, 0, 0.74, SEA),
              (4.7, h, 0.86, NIGHT), (5.5, 0, 0.66, CLAY))
    body = f'<rect width="{w}" height="{h}" fill="{PAPER}"/>'
    for at, y, radius, colors in arches:
        radius *= unit if y else drop
        for turn in (-DESKTOPS, 0, DESKTOPS):
            cx = (at + turn - desktop) * w
            if -radius < cx < w + radius:
                body += "".join(f'<circle cx="{cx:.1f}" cy="{y}" r="{radius * (1 - ring / 8):.1f}" fill="{color}"/>'
                                for ring, color in enumerate(colors))
    return document(w, h, body)


# Fruit
SHINE = '<path d="M-44 6C-44-24-28-46-8-52" stroke="{}" stroke-width="10" fill="none" stroke-linecap="round"/>'
CALYX = "".join(f'<path d="M0-4C-13-16-13-32 0-44C13-32 13-16 0-4Z" fill="{fill}" transform="translate(0 -60) '
                f'rotate({turn}) scale(.92)"/>'
                for turn, fill in ((-105, "#3f875c"), (105, "#3f875c"), (-150, "#5fa777"), (150, "#5fa777"),
                                   (180, "#4d9868"))) + '<circle cy="-62" r="10" fill="#4d9868"/>'
BERRY = "M0 84C-28 74-72 30-70-16C-68-52-34-70 0-64C34-70 68-52 70-16C72 30 28 74 0 84Z"
SEEDS = "".join(f'<ellipse cx="{x}" cy="{y}" rx="3.6" ry="5.6" fill="#ffd489"/>'
                for x, y in ((22, -20), (46, -6), (-20, 4), (6, 14), (32, 20), (-38, 28), (-10, 36), (16, 46), (-4, 62)))
STRAWBERRY = f'<path d="{BERRY}" fill="#e63950"/>{SHINE.format("#ff8f98")}{SEEDS}{CALYX}'
HALF_BERRY = (f'<path d="{BERRY}" fill="#e63950"/><path d="{BERRY}" fill="#ff8088" transform="translate(0 2) scale(.84)"/>'
              f'<path d="{BERRY}" fill="#ffe9e2" transform="translate(0 4) scale(.44)"/>'
              + "".join(f'<path d="M{x} {y}L{x * 1.55:.0f} {(y - 6) * 1.5 + 6:.0f}" stroke="#ffe9e2" stroke-width="5" '
                        'stroke-linecap="round"/>'
                        for x, y in ((-31, -14), (-30, 8), (-19, 27), (31, -14), (30, 8), (19, 27), (0, 42)))
              + CALYX)
ORANGE = (f'<circle r="72" fill="#ff8f1f"/>{SHINE.format("#ffc680")}'
          + "".join(f'<circle cx="{x}" cy="{y}" r="3" fill="#e57410"/>'
                    for x, y in ((18, 30), (34, 12), (4, 48), (40, 36), (-16, 40), (22, 54), (50, -8))))
ORANGE_SLICE = '<circle r="70" fill="#ff8f1f"/><circle r="59" fill="#fff1d8"/>' + "".join(
    f'<path d="M0-12L-10-46Q0-55 10-46Z" fill="#ffa63d" stroke="#ffa63d" stroke-width="6" '
    f'stroke-linejoin="round" transform="rotate({turn * 36})"/>' for turn in range(10))


def blueberry(x, y, size, turn):
    crown = "".join(f'<path d="M-9-10L0-27L9-10Z" fill="#26346f" transform="rotate({i * 72})"/>' for i in range(5))
    return (f'<g transform="translate({x} {y}) scale({size})"><circle r="50" fill="#4a66c4"/>'
            '<path d="M-31 6C-31-16-19-31-4-35" stroke="#93aaf0" stroke-width="8" fill="none" stroke-linecap="round"/>'
            f'<g transform="translate(13 13) rotate({turn})">{crown}<circle r="12" fill="#26346f"/>'
            '<circle r="7" fill="#3a4f9f"/></g></g>')


BLUEBERRIES = blueberry(-36, -14, 0.96, 10) + blueberry(38, -18, 0.9, 40) + blueberry(4, 40, 1, 25)
BLUEBERRY_PAIR = blueberry(-28, -12, 1.12, 30) + blueberry(40, 28, 0.94, 0)

# The leaves grow from the rind, the flesh points down.
WEDGE = ('<path d="M-92-30Q0-104 92-30L8 82Q0 92-8 82Z" fill="#2f8f57"/>'
         '<path d="M-82-22Q0-88 82-22L7 78Q0 87-7 78Z" fill="#d8f2c4"/>'
         '<path d="M-73-13Q0-72 73-13L6 74Q0 82-6 74Z" fill="#ff5d68"/>'
         + "".join(f'<path d="M0-8C6-1 6 6 0 8C-6 6-6-1 0-8Z" fill="#4a2230" transform="translate({x} {y})"/>'
                   for x, y in ((-38, -10), (0, -22), (38, -10), (-18, 14), (18, 14), (0, 42))))
MELON = ('<clipPath id="melon"><circle r="74"/></clipPath><circle r="74" fill="#3fa564"/><g clip-path="url(#melon)">'
         + "".join(f'<path d="M0-78C{x}-40 {x} 40 0 78" stroke="#237a48" stroke-width="{width}" fill="none"/>'
                   for x, width in ((-112, 11), (-58, 13), (0, 13), (58, 13), (112, 11)))
         + f'</g>{SHINE.format("#8fd6a2")}')
KIWI = (f'<ellipse rx="66" ry="76" fill="#a8743f"/>{SHINE.format("#d0a06a")}<circle cy="74" r="7" fill="#7c5029"/>'
        + "".join(f'<path d="M{x} {y}l4 9" stroke="#83562c" stroke-width="4" stroke-linecap="round"/>'
                  for x, y in ((20, -34), (40, -8), (8, 0), (-24, 14), (26, 24), (0, 36), (-34, 36), (-8, -28))))
KIWI_SLICE = ('<circle r="72" fill="#a8743f"/><circle r="64" fill="#8cc63f"/><circle r="44" fill="#a9d95c"/>'
              + "".join(f'<path d="M0-26V-54" stroke="#c9ea8c" stroke-width="5" stroke-linecap="round" '
                        f'transform="rotate({turn * 30})"/>' for turn in range(12))
              + '<ellipse rx="21" ry="18" fill="#f4f8d8"/>'
              + "".join(f'<ellipse cy="-36" rx="3.8" ry="6.4" fill="#2c3318" transform="rotate({turn * 30 + 15})"/>'
                        for turn in range(12)))

# Background, whole fruit, cut fruit, and how many in five are cut.
FRUIT = (("#dff0f5", WHOLE, SLICE, 1), ("#ffe1de", STRAWBERRY, HALF_BERRY, 1), ("#d9f0e3", ORANGE, ORANGE_SLICE, 1),
         ("#fdebc8", BLUEBERRIES, BLUEBERRY_PAIR, 1), ("#e6e0f8", MELON, WEDGE, 3), ("#ffe2cc", KIWI, KIWI_SLICE, 3))


def lemons(w, h, desktop):
    """The Lemons pattern with another fruit on each desktop.

    Rows run on across the strip. No fruit lies on a desktop's edge, only
    leaves do, so the two flat colours meet cleanly.
    """
    scale = min(w / 1500, h / 1440)
    columns = round(w / (250 * scale))
    step, row_step, reach = w / columns, 230 * scale, 96 * scale
    _, mark_y = mark_spot(w, h)
    body = f'<rect width="{w}" height="{h}" fill="{FRUIT[desktop][0]}"/>'
    for place in (desktop - 1, desktop, desktop + 1):
        _, whole, cut, share = FRUIT[place % DESKTOPS]
        rng = random.Random(4)
        for row in range(-1, math.ceil(mark_y / row_step) + 2):
            for column in range(columns):
                x = (column + (0.25 if row % 2 else 0.75)) * step + rng.uniform(-22, 22) * scale
                y = mark_y - row * row_step + rng.uniform(-22, 22) * scale
                turn, size = rng.uniform(-50, 50), scale * rng.uniform(0.82, 1.02)
                if row == 0 and column == columns - 1:
                    continue
                x = min(max(x, reach), w - reach) + (place - desktop) * w
                motif = cut if (column * 2 + row * 3) % 5 < share else whole
                body += (f'<g transform="translate({x:.0f} {y:.0f}) rotate({turn:.0f}) scale({size:.3f})">'
                         f"{LEAVES}{motif}</g>")
    return document(w, h, body)


# Atoll
# Sea to land, by desktop. The colours change gradually from one middle to the next.
ATOLL = (("#0f4c75", "#16679a", "#2188b6", "#3fb0cc", "#86d6d8", "#f8e7bf", "#a9d18e", "#5fa777"),
         ("#123a6b", "#1d5596", "#3277bd", "#5aa2d8", "#9fd0ea", "#fbe3c8", "#f0b48a", "#d9825f"),
         ("#33296b", "#4b3d94", "#6a59b8", "#9482d4", "#c6b5ec", "#fbe6e0", "#f5aebb", "#dd7896"),
         ("#5b2560", "#80387f", "#a85093", "#d072a2", "#eea9bb", "#ffe9d6", "#f9bd8c", "#e88a62"),
         ("#2c2f7a", "#3f489f", "#5a69c2", "#8597dc", "#bccbf2", "#fdebd3", "#f2c48f", "#cf9a6a"),
         ("#0d4560", "#13637d", "#1f8799", "#4fb1b5", "#9bdad0", "#fbeccb", "#c9dc8f", "#7fb36a"))
SHORES = (-0.69, -0.307, -0.081, 0.147, 0.365, 0.694, 1.040)


def heights(u, v):
    """Hills and basins along the strip. `u` counts desktops, `v` runs down in screen widths."""
    def hills(rng, count, top, bottom):
        return [(rng.uniform(0, DESKTOPS), rng.uniform(top, bottom), rng.uniform(0.1, 0.25), rng.uniform(-0.75, 1))
                for _ in range(count)]

    # The second group lies above a 16:9 screen and shows on taller ones.
    places = hills(np.random.default_rng(5), 64, -0.1, 0.66) + hills(np.random.default_rng(6), 96, -1.5, -0.35)
    x, y, size, height = np.array(places).T
    across = (u[:, None] - x + DESKTOPS / 2) % DESKTOPS - DESKTOPS / 2
    down = v[:, None] - y
    field = (height * np.exp(-down ** 2 / (2 * size ** 2))) @ np.exp(-0.8 * across ** 2 / (2 * size ** 2)).T
    for waves, amount in ((23, 0.05), (41, 0.03)):
        bend, turn = 5 * np.sin(v * 9 + waves), math.tau * waves * u / DESKTOPS
        shore = np.outer(np.cos(bend), np.sin(turn)) + np.outer(np.sin(bend), np.cos(turn))
        field += amount * np.cos(v * waves * 0.9)[:, None] * shore
    return field.astype(np.float32)


def atoll(w, h, desktop):
    """Islands and lagoons in layers of cut paper, each with a soft shadow on the one below."""
    # Shadows reach over the edge, so draw more than the desktop shows.
    spare = w // 16
    u = desktop + (np.arange(-spare, w + spare) + 0.5) / w
    v = 0.5625 - (h - np.arange(-spare, h + spare) - 0.5) / w
    field = heights(u, v)
    slope = np.hypot(*np.gradient(field)) + 1e-6
    colors = np.array([[[int(c[i:i + 2], 16) for i in (1, 3, 5)] for c in sheet] for sheet in ATOLL], np.float32)
    at = (u - 0.5) % DESKTOPS
    place, part = at.astype(int), (at % 1)[:, None, None]
    part = (part * part * (3 - 2 * part)).astype(np.float32)
    colors = colors[place] * (1 - part) + colors[(place + 1) % DESKTOPS] * part
    image = np.broadcast_to(colors[None, :, 0], (*field.shape, 3)).copy()
    for layer, level in enumerate(SHORES, 1):
        sheet = np.clip((field - level) / slope + 0.5, 0, 1)
        shadow = Image.fromarray((sheet * 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(w / 107))
        shadow = np.roll(np.asarray(shadow, np.float32) / 255, (round(w / 137), round(w / 240)), (0, 1))
        image *= (1 - 0.3 * shadow * (1 - sheet))[..., None]
        image += (colors[None, :, layer] - image) * sheet[..., None]
    return image[spare:-spare, spare:-spare] / 255


# Tiles
# Each pattern draws one 240 x 240 tile from its ground and three colours.


def petal_tile(rng, colors):
    return ("".join(f'<path d="M0 0C10 60 60 110 120 120C110 60 60 10 0 0Z" fill="{colors[1 + turn % 2]}" '
                    f'transform="rotate({turn * 90} 120 120)"/>' for turn in range(4))
            + f'<circle cx="120" cy="120" r="22" fill="{colors[3]}"/>'
            + "".join(f'<path d="M92 0A28 28 0 0 0 148 0Z" fill="{colors[3]}" transform="rotate({turn * 90} 120 120)"/>'
                      for turn in range(4)))


def ring_tile(rng, colors):
    return "".join(f'<path d="M0 0H{size}A{size} {size} 0 0 1 0 {size}Z" fill="{colors[color]}"/>'
                   for size, color in ((220, 1), (168, 0), (116, 2), (64, 3)))


def star_tile(rng, colors):
    def star(outer, inner):
        corners = ((inner if i % 2 else outer, i * math.pi / 8) for i in range(16))
        return " ".join(f"{120 + size * math.cos(at):.1f},{120 + size * math.sin(at):.1f}" for size, at in corners)

    return ("".join(f'<path d="M0 0H70L0 70Z" fill="{colors[2]}" transform="rotate({turn * 90} 120 120)"/>'
                    for turn in range(4))
            + f'<polygon points="{star(120, 84)}" fill="{colors[1]}"/><polygon points="{star(76, 50)}" '
              f'fill="{colors[0]}"/><polygon points="{star(42, 26)}" fill="{colors[3]}"/>')


def bridge_tile(rng, colors):
    return "".join(f'<path d="M0 {y}A120 120 0 0 1 240 {y}Z" fill="{color}"/>'
                   f'<path d="M60 {y}A60 60 0 0 1 180 {y}Z" fill="{colors[0]}"/>'
                   for y, color in zip((120, 240), rng.sample(colors[1:], 2)))


def sun_tile(rng, colors):
    ray = rng.choice(colors[1:3])
    turns = [(math.radians(20 * i), math.radians(20 * i + 10)) for i in range(5)]
    return ("".join(f'<path d="M0 0L{350 * math.cos(a):.1f} {350 * math.sin(a):.1f}L{350 * math.cos(b):.1f} '
                    f'{350 * math.sin(b):.1f}Z" fill="{ray}"/>' for a, b in turns)
            + f'<path d="M0 0H92A92 92 0 0 1 0 92Z" fill="{colors[3]}"/><path d="M0 0H52A52 52 0 0 1 0 52Z" '
              f'fill="{colors[0]}"/>')


def drop_tile(rng, colors):
    drop, dot = rng.sample(colors[1:], 2)
    return (f'<path d="M0 0H120A120 120 0 1 1 0 120Z" fill="{drop}"/><circle cx="120" cy="120" r="66" '
            f'fill="{colors[0]}"/><circle cx="120" cy="120" r="34" fill="{dot}"/>')


# Pattern, ground and three colours, whether the tiles are turned at random, and the
# size of the middle that the mark takes in one tile.
GLAZES = ((petal_tile, ("#f7f1e3", "#2c5fa8", "#6fa3dc", "#f2b33d"), False, 23),
          (ring_tile, ("#fbeee2", "#e8674a", "#f5a97f", "#a5353f"), True, 0),
          (star_tile, ("#eef5ee", "#2f8f7c", "#8fcdb6", "#f0b94c"), False, 44),
          (bridge_tile, ("#fdf0ea", "#ef7f9a", "#7c5cc4", "#f8b7a6"), True, 0),
          (sun_tile, ("#fff5dc", "#f2a22e", "#e9743a", "#2f6f73"), True, 0),
          (drop_tile, ("#e9f0fb", "#3f5fc0", "#8fb2ee", "#f28c6a"), True, 36))


def tile_columns(w, h):
    return 8 if w > h else 5


def tile_mark(w, h, desktop):
    """Centre of the mark: the middle of the last tile, or the corner where a tile has no middle."""
    if not GLAZES[desktop][3]:
        return mark_spot(w, h)
    size = w // tile_columns(w, h)
    row = 0 if w > h else 1
    return w - size / 2, h + size // 4 - (row + 0.5) * size


def tiles(w, h, desktop):
    """Another tile pattern on each desktop. Whole tiles end at the sides, so the walls meet cleanly.

    The mark sits on a plain round.
    """
    columns = tile_columns(w, h)
    size = w // columns
    draw, colors, turned, middle = GLAZES[desktop]
    body = f'<rect width="{w}" height="{h}" fill="{colors[0]}"/>'
    rng = random.Random(5 + desktop)
    # Rows count from the bottom, so that every screen shape shows the same wall.
    # The five rows of a 16:9 screen come first.
    for row in (4, 3, 2, 1, 0, *range(5, math.ceil(h / size + 0.25))):
        y = h + size // 4 - (row + 1) * size
        for column in range(8):
            turn = rng.randrange(4) * 90 if turned else 0
            tile = draw(rng, colors)
            if column < columns:
                body += (f'<svg x="{column * size}" y="{y}" width="{size}" height="{size}" viewBox="0 0 240 240">'
                         f'<g transform="rotate({turn} 120 120)">{tile}</g></svg>')
    mark_x, mark_y = tile_mark(w, h, desktop)
    room = max(middle * size / 240, 0.022 * h) if middle else 0.026 * h
    body += f'<circle cx="{mark_x:.1f}" cy="{mark_y:.1f}" r="{room:.1f}" fill="{colors[0]}"/>'
    return document(w, h, body)
