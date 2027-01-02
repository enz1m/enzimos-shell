#!/usr/bin/env python3
"""Reproducible generator for the still wallpapers enzimOS ships in assets/wallpapers.

    tools/wallpapers/make-wallpapers.py OUTPUT_DIRECTORY [--only 1 6]

Writes enzimos-<design>[-dark|-light].webp at 3840x2160, the variants for other
screen shapes under aspects/, and, from Graphite (dark), the 1920x1080 fallback
picture assets/wallpaper.png. The shipped set omits --label. Deterministic:
fixed seeds, no network. Needs Pillow, numpy, ImageMagick and rsvg-convert (for
the vector mark). The drafting label uses JetBrains Mono from ./fonts (SIL OFL).
"""

from __future__ import annotations

import argparse
import io
import math
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

import drawings
import loops

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
MARK_SVG = ROOT / "assets/brand/enzimos-mark-small.svg"
FONTS = HERE / "fonts"
JETBRAINS = FONTS / "JetBrainsMono-Regular.ttf"
ARCHIVO = FONTS / "Archivo[wdth,wght].ttf"

FULL = (3840, 2160)
# Variants for other screen shapes, so the mark keeps its place instead of being
# cropped away by fill scaling. The Shell picks the one nearest the output's shape.
ASPECTS = {
    "16x10": (3840, 2400),
    "3x2": (3840, 2560),
    "4x3": (3200, 2400),
    "21x9": (3440, 1440),
    "9x16": (2160, 3840),
}
# The release label set beside the mark, in the wordmark's typeface; None for none.
LABEL = None
LABEL_STYLE = "inline"
F32 = np.float32

# Vectorized sRGB and OKLab conversions operate on (..., 3) float32 arrays.


def s2l(c):
    c = np.asarray(c, F32)
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4).astype(F32)


def l2s(c):
    c = np.clip(c, 0.0, 1.0)
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.power(c, 1 / 2.4) - 0.055).astype(F32)


_M1 = np.array([[0.4122214708, 0.5363325363, 0.0514459929],
                [0.2119034982, 0.6806995451, 0.1073969566],
                [0.0883024619, 0.2817188376, 0.6299787005]], F32)
_M2 = np.array([[0.2104542553, 0.7936177850, -0.0040720468],
                [1.9779984951, -2.4285922050, 0.4505937099],
                [0.0259040371, 0.7827717662, -0.8086757660]], F32)
_M2i = np.linalg.inv(_M2.astype(np.float64)).astype(F32)
_M1i = np.linalg.inv(_M1.astype(np.float64)).astype(F32)


def lin2lab(rgb):
    lms = np.cbrt(rgb @ _M1.T)
    return (lms @ _M2.T).astype(F32)


def lab2lin(lab):
    lms = lab @ _M2i.T
    return ((lms ** 3) @ _M1i.T).astype(F32)


def hexlab(h: str):
    h = h.lstrip("#")
    rgb = np.array([int(h[i:i + 2], 16) / 255 for i in (0, 2, 4)], F32)
    return lin2lab(s2l(rgb))


def lch(L, C, hdeg):
    """OKLCH -> OKLab, reducing chroma until it fits sRGB (as theme_palette.rs)."""
    hr = math.radians(hdeg)
    for _ in range(40):
        lab = np.array([L, C * math.cos(hr), C * math.sin(hr)], F32)
        rgb = lab2lin(lab)
        if np.all(rgb > -1e-4) and np.all(rgb < 1 + 1e-4):
            return lab
        C *= 0.93
    return lab


def labhex(lab) -> str:
    rgb = l2s(lab2lin(np.asarray(lab, F32)))
    return "#" + "".join(f"{int(round(float(v) * 255)):02x}" for v in rgb)


def lab_lch(lab):
    L, a, b = (float(x) for x in lab)
    return L, math.hypot(a, b), math.degrees(math.atan2(b, a)) % 360


# Match the desktop accent seed.
ACCENT = "#0a84ff"
_, _ACC_C, HUE = lab_lch(hexlab(ACCENT))
INK, PAPER, SHEET = "#151415", "#ede8df", "#111a24"
DRAFT, MARK = "#8fbde8", "#f2b05e"


def tinted(mode: str):
    """The blue Tinted palette's planes, accent and accent_soft (theme_palette.rs)."""
    wash = 0.40
    if mode == "dark":
        tones = [(0.231, 1.0), (0.273, 1.0), (0.311, 1.1), (0.343, 1.2), (0.396, 1.6)]
        planes = [lch(l, 0.022 * w, HUE) for l, w in tones]
        acc_l = min(max(lab_lch(hexlab(ACCENT))[0], 0.64), 0.80)
        soft = lch(0.27 + 0.12 * wash, _ACC_C * wash * 0.8, HUE)
    else:
        tones = [(0.959, 0.8), (1.0, 0.0), (0.918, 1.0), (0.985, 0.4), (0.883, 1.4)]
        planes = [lch(l, 0.017 * w, HUE) for l, w in tones]
        acc_l = 0.53
        soft = lch(0.96 - 0.08 * wash, _ACC_C * wash * 0.8, HUE)
    return planes, lch(acc_l, _ACC_C, HUE), soft


# Normalize to canvas height so different aspect ratios preserve the composition.


@dataclass
class Canvas:
    W: int
    H: int

    def __post_init__(self):
        self.aspect = self.W / self.H
        self.u = ((np.arange(self.W, dtype=F32) + 0.5 - self.W / 2) / self.H)[None, :]
        self.v = ((np.arange(self.H, dtype=F32) + 0.5) / self.H)[:, None]
        self.px = 1.0 / self.H  # one pixel in normalised units

    def fill(self, lab):
        return np.broadcast_to(np.asarray(lab, F32), (self.H, self.W, 3)).copy()

    def right(self, m):
        return self.aspect / 2 - m

    def left(self, m):
        return -self.aspect / 2 + m


def paint(img, lab, alpha):
    """img <- mix(img, lab, alpha) in OKLab. alpha (H,W) or (H,1) etc."""
    a = np.clip(alpha, 0, 1).astype(F32)[..., None]
    img *= (1 - a)
    img += a * np.asarray(lab, F32)


def paint_field(img, field_lab, alpha):
    a = np.clip(alpha, 0, 1).astype(F32)[..., None]
    img *= (1 - a)
    img += a * field_lab


def smooth(e0, e1, x):
    t = np.clip((x - e0) / (e1 - e0), 0, 1)
    return (t * t * (3 - 2 * t)).astype(F32)


def gauss(c: Canvas, cx, cy, rx, ry=None, rot=0.0):
    ry = rx if ry is None else ry
    du, dv = c.u - cx, c.v - cy
    if rot:
        cs, sn = math.cos(rot), math.sin(rot)
        du, dv = du * cs + dv * sn, -du * sn + dv * cs
    return np.exp(-((du / rx) ** 2 + (dv / ry) ** 2)).astype(F32)


def vgrad(c: Canvas, stops):
    """Vertical OKLab gradient from [(v, lab), ...] -> (H,1,3)."""
    vs = np.array([s[0] for s in stops], F32)
    out = np.empty((c.H, 1, 3), F32)
    for k in range(3):
        out[:, 0, k] = np.interp(c.v[:, 0], vs, [float(s[1][k]) for s in stops])
    return out


def line_alpha(dist, width_px, c: Canvas):
    """Antialiased stroke coverage from a distance field in normalised units."""
    d = np.abs(dist) / c.px
    return np.clip(width_px / 2 + 0.5 - d, 0, 1).astype(F32)




def grain_field(W, H, seed, amount):
    """Fine monochrome grain, roughly the enzwall `still` grain: ~2/255 sRGB."""
    rng = np.random.default_rng(seed)
    n = rng.standard_normal((H, W), dtype=F32)
    # A light 3-tap softening so it reads as film rather than per-pixel noise.
    s = n.copy()
    s[1:, :] += 0.5 * n[:-1, :]
    s[:-1, :] += 0.5 * n[1:, :]
    s[:, 1:] += 0.5 * n[:, :-1]
    s[:, :-1] += 0.5 * n[:, 1:]
    s *= amount / s.std()
    return s


def color_grain(W, H, seed, amount):
    """Grain in the colour channels only, in the 2 x 2 blocks WebP stores colour in.

    WebP rounds colour more coarsely than brightness, so a faint gradient under
    grey grain alone comes out in bands.
    """
    blue, red = np.random.default_rng(seed).standard_normal((2, (H + 1) // 2, (W + 1) // 2), dtype=F32) * amount
    rgb = np.stack([1.402 * red, -0.344 * blue - 0.714 * red, 1.772 * blue], -1)
    return rgb.repeat(2, 0).repeat(2, 1)[:H, :W]


def unstep(img, radius=32):
    """Smooth the 8-bit steps of a rasterised gradient; anything stronger stays as it is."""
    size = 2 * radius + 1
    soft = np.empty_like(img)
    for channel in range(3):
        plane = img[..., channel]
        for _ in range(4):  # twice along each axis
            total = np.cumsum(np.pad(plane, ((0, 0), (radius + 1, radius)), mode="edge"), axis=1, dtype=np.float64)
            plane = ((total[:, size:] - total[:, :-size]) / size).astype(F32).T
        soft[..., channel] = plane
    return np.where(np.abs(soft - img).max(axis=-1, keepdims=True) < 1.2 / 255, soft, img)


def finish(lab, seed, grain=2.0, color=0.0):
    """OKLab -> 8-bit sRGB with grain (in code values) and TPDF dither."""
    H, W, _ = lab.shape
    out = np.empty((H, W, 3), np.uint8)
    g = grain_field(W, H, seed, grain / 255.0)
    tint = color_grain(W, H, seed + 2, color / 255.0) if color else None
    rng = np.random.default_rng(seed + 1)
    step = 540
    for y0 in range(0, H, step):
        sl = slice(y0, min(H, y0 + step))
        s = l2s(lab2lin(lab[sl]))
        # Grain is a touch weaker in deep shadows and highlights, like film.
        lum = s.mean(axis=2, keepdims=True)
        s += g[sl][..., None] * (0.55 + 0.9 * lum * (1 - lum) * 1.8)
        if tint is not None:
            s += tint[sl]
        d = (rng.random(s.shape[:2] + (1,), dtype=F32) - rng.random(s.shape[:2] + (1,), dtype=F32)) / 255
        s = s * 255 + d * 255 + 0.5
        out[sl] = np.clip(s, 0, 255).astype(np.uint8)
    return out


def resize_f(im: Image.Image, size, seed=7) -> Image.Image:
    """Downscale in float and re-dither, so previews keep the masters' smooth
    gradients (an 8-bit resize drops the grain and bands)."""
    chans = []
    for ch in im.convert("RGB").split():
        f = ch.convert("F").resize(size, Image.LANCZOS)
        chans.append(np.asarray(f, F32))
    a = np.stack(chans, -1)
    rng = np.random.default_rng(seed)
    g = grain_field(size[0], size[1], seed, 1.4)[..., None]
    a += g + (rng.random(a.shape[:2] + (1,), dtype=F32) - rng.random(a.shape[:2] + (1,), dtype=F32))
    return Image.fromarray(np.clip(a + 0.5, 0, 255).astype(np.uint8))


_MARK_CACHE: dict[int, np.ndarray] = {}


def mark_alpha(size: int) -> np.ndarray:
    """Coverage of the enzimOS mark (vector), rasterised by rsvg-convert."""
    if size not in _MARK_CACHE:
        big = subprocess.run(["rsvg-convert", "-w", str(size * 4), "-h", str(size * 4), str(MARK_SVG)],
                             check=True, capture_output=True).stdout
        im = Image.open(io.BytesIO(big)).convert("RGBA").getchannel("A")
        im = im.resize((size, size), Image.LANCZOS)
        _MARK_CACHE[size] = np.asarray(im, F32) / 255
    return _MARK_CACHE[size]


def place_mark(img, c: Canvas, tone_lab, strength, corner="br", size=drawings.MARK_SIZE,
               margin=drawings.MARK_MARGIN):
    """Small, low-contrast mark in a corner, clear of bar, dock and clock, with the
    optional release label beside it (inline) or under it (stacked). `corner` can also
    be the centre of the mark."""
    s = max(16, int(round(size * c.H)))
    m = int(round(margin * c.H))
    label = label_alpha(c, s) if LABEL else None
    stacked = label is not None and LABEL_STYLE == "stacked"
    gap = int(round(s * (0.30 if stacked else 0.34)))
    y0 = c.H - m - s
    if stacked:
        y0 -= gap + label.shape[0]
    if corner == "br":
        x0 = c.W - m - s
        if stacked:
            x0 = min(x0, c.W - m - (s + label.shape[1]) // 2)
    elif corner == "bl":
        x0 = m
        if stacked:
            x0 = max(x0, m + (label.shape[1] - s) // 2)
    elif isinstance(corner, tuple):
        x0, y0 = (round(at - s / 2) for at in corner)
    else:
        raise ValueError(corner)
    paint(img[y0:y0 + s, x0:x0 + s], tone_lab, mark_alpha(s) * strength)
    if label is None:
        return
    lh, lw = label.shape
    if stacked:
        lx, ly = x0 + (s - lw) // 2, y0 + s + gap
    else:
        lx = x0 - gap - lw if corner == "br" else x0 + s + gap
        ly = y0 + (s - lh) // 2
    paint(img[ly:ly + lh, lx:lx + lw], tone_lab, label * strength)


def label_alpha(c: Canvas, mark: int) -> np.ndarray:
    """Coverage of LABEL in capitals with wide tracking, Archivo at width 125, its
    cap height a third of the mark."""
    text = LABEL.upper()
    cap = mark * 0.36
    size = 8
    probe = font(ARCHIVO, 100, wght=600, wdth=125)
    cap_ratio = (probe.getbbox("H")[3] - probe.getbbox("H")[1]) / 100
    size = max(8, int(round(cap / cap_ratio)))
    ss = 4
    f = font(ARCHIVO, size * ss, wght=600, wdth=125)
    track = 0.16 * size * ss
    widths = [f.getlength(ch) for ch in text]
    width = int(sum(widths) + track * (len(text) - 1)) + 2 * ss
    top, bottom = f.getbbox("H")[1], f.getbbox("H")[3]
    canvas = Image.new("L", (width, bottom - top + 2 * ss), 0)
    draw = ImageDraw.Draw(canvas)
    x = 0.0
    for ch, w in zip(text, widths):
        draw.text((x + ss, ss - top), ch, font=f, fill=255)
        x += w + track
    small = canvas.resize((max(1, canvas.width // ss), max(1, canvas.height // ss)), Image.LANCZOS)
    return np.asarray(small, F32) / 255


def font(path, size, opsz=None, wght=None, wdth=None):
    f = ImageFont.truetype(str(path), size)
    axes = []
    try:
        var_axes = f.get_variation_axes()
    except OSError:
        return f
    for ax in var_axes:
        n = ax["name"]
        n = n.decode() if isinstance(n, bytes) else n
        val = {"Optical size": opsz, "Weight": wght, "Width": wdth}.get(n)
        axes.append(ax["default"] if val is None else val)
    if axes:
        f.set_variation_by_axes(axes)
    return f


def text_mask(c: Canvas, txt, fnt, anchor_xy, anchor="mm", ss=1):
    m = Image.new("L", (c.W, c.H), 0)
    ImageDraw.Draw(m).text(anchor_xy, txt, font=fnt, fill=255, anchor=anchor)
    return np.asarray(m, F32) / 255



DESIGNS = []
WEBP = dict(quality=92, method=4)
# Hard edges and strong colours take far more space than the soft designs, so
# the drawn pictures carry less grain and pack harder.
DRAWN = dict(grain=1.4, webp=dict(quality=90, method=6))
# For drawings with wide faint gradients.
FAINT = dict(DRAWN, color=1.25)


def design(num, slug, name, variants, grain=2.0, webp=WEBP, color=0.0):
    def wrap(fn):
        DESIGNS.append(dict(num=num, slug=slug, name=name, variants=variants, grain=grain, webp=webp, color=color,
                            fn=fn))
        return fn
    return wrap


# Deep Field
@design(1, "deep-field", "Deep Field", ["dark", "light"])
def d_deep_field(c: Canvas, var):
    if var == "dark":
        top, mid, bot = lch(0.155, 0.030, HUE + 8), lch(0.19, 0.050, HUE), lch(0.24, 0.085, HUE - 2)
        glow, core, lift = lch(0.47, 0.150, HUE - 3), lch(0.62, 0.150, HUE - 8), lch(0.30, 0.06, HUE + 25)
    else:
        top, mid, bot = lch(0.975, 0.008, HUE), lch(0.945, 0.020, HUE), lch(0.90, 0.045, HUE)
        glow, core, lift = lch(0.80, 0.090, HUE - 3), lch(0.74, 0.115, HUE - 8), lch(0.95, 0.025, HUE + 30)
    img = c.fill(top)
    paint_field(img, vgrad(c, [(0, top), (0.55, mid), (1, bot)]), np.ones((c.H, 1), F32))
    # Broad glow from below-right; its long tail stays soft through the middle.
    paint(img, glow, 0.95 * gauss(c, 0.38, 1.30, 1.05, 0.78))
    paint(img, core, 0.70 * gauss(c, 0.46, 1.14, 0.50, 0.30))
    paint(img, lift, 0.55 * gauss(c, -0.85, -0.15, 0.70, 0.45))
    vig = smooth(0.55, 1.25, np.sqrt((c.u / 0.95) ** 2 + ((c.v - 0.55) / 0.62) ** 2))
    paint(img, top if var == "dark" else lch(0.97, 0.01, HUE), 0.35 * vig * (1 - smooth(0.35, 0.75, c.v)))
    tone = lch(0.80, 0.05, HUE) if var == "dark" else lch(0.40, 0.08, HUE)
    place_mark(img, c, tone, 0.22 if var == "dark" else 0.18)
    return img


# Veil
@design(2, "veil", "Veil", ["dark"])
def d_veil(c: Canvas, var):
    base_top, base_bot = lch(0.14, 0.025, HUE + 20), lch(0.18, 0.040, HUE - 10)
    img = c.fill(base_top)
    paint_field(img, vgrad(c, [(0, base_top), (1, base_bot)]), np.ones((c.H, 1), F32))

    def ribbon(uc, ul, cy, amp, freq, phase, tilt, width, tail, lab, strength):
        """A soft luminous band along a curve; a long faint tail rises above it."""
        crest = cy + amp * np.sin(freq * c.u + phase) + tilt * (c.u - uc)
        d = c.v - crest
        w = width * (0.8 + 0.4 * np.cos(1.3 * c.u + phase))
        body = np.where(d < 0, 0.75 * np.exp(d / tail) + 0.25 * np.exp(-(d / w) ** 2),
                        np.exp(-(d / w) ** 2)).astype(F32)
        along = np.exp(-((c.u - uc) / ul) ** 2)
        paint(img, lab, strength * body * along)

    ribbon(0.55, 0.75, 0.24, 0.05, 2.4, 0.4, -0.22, 0.07, 0.16, lch(0.50, 0.10, 200), 0.60)
    ribbon(0.75, 0.60, 0.20, 0.04, 3.0, 1.9, -0.26, 0.05, 0.12, lch(0.58, 0.13, HUE - 5), 0.55)
    ribbon(-0.65, 0.70, 0.86, 0.04, 2.2, 2.6, -0.16, 0.07, 0.18, lch(0.46, 0.12, HUE + 12), 0.55)
    ribbon(-0.85, 0.55, 0.90, 0.03, 2.9, 0.3, -0.18, 0.05, 0.12, lch(0.47, 0.12, 300), 0.40)
    # Keep the middle quiet for the clock.
    paint(img, lch(0.155, 0.032, HUE + 5), 0.45 * gauss(c, 0.0, 0.47, 0.55, 0.20))
    place_mark(img, c, lch(0.78, 0.05, HUE), 0.20)
    return img


# Swatches
@design(4, "swatches", "Swatches", ["dark", "light"])
def d_swatches(c: Canvas, var):
    dark = var == "dark"
    planes, _, _ = tinted(var)
    base = planes[0] if dark else lch(0.955, 0.012, HUE)
    img = c.fill(base)
    paint(img, lch(0.27, 0.03, HUE) if dark else lch(0.985, 0.006, HUE), 0.6 * gauss(c, 0, 0.45, 0.9, 0.5))
    hues = [(HUE, "blue"), (275, "indigo"), (200, "teal"), (60, "amber"), (330, "pink")]

    def card(cx, cy, w, h, rot, r, hue, L, C, alpha, shadow=True):
        cs, sn = math.cos(rot), math.sin(rot)
        du, dv = c.u - cx, c.v - cy
        x, y = du * cs + dv * sn, -du * sn + dv * cs
        qx, qy = np.abs(x) - (w / 2 - r), np.abs(y) - (h / 2 - r)
        sd = np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) + np.minimum(np.maximum(qx, qy), 0) - r
        if shadow:
            sh = 1 - smooth(-0.01, 0.07, sd - 0.012)
            paint(img, lch(0.10, 0.02, HUE) if dark else lch(0.55, 0.03, HUE), (0.35 if dark else 0.16) * sh)
        a = 1 - smooth(-1.2 * c.px, 1.2 * c.px, sd)
        # Each card carries a gentle top-to-bottom light falloff.
        shade = (y / h).astype(F32)
        Lf = L + (0.025 if dark else 0.012) * (-shade)
        lab = np.stack(np.broadcast_arrays(Lf, F32(C * math.cos(math.radians(hue))) + 0 * Lf,
                                           F32(C * math.sin(math.radians(hue))) + 0 * Lf), -1)
        paint_field(img, lab, alpha * a)

    if dark:
        Ls, Cs = [0.36, 0.40, 0.44, 0.50, 0.42], 0.055
    else:
        Ls, Cs = [0.90, 0.88, 0.86, 0.91, 0.89], 0.040
    fan = [(-0.95, 1.02, 0.80, 0.60, -0.40), (-0.80, 1.07, 0.80, 0.60, -0.22), (-0.62, 1.12, 0.80, 0.60, -0.05)]
    for (cx, cy, w, h, rot), (hue, _), L in zip(fan, hues[:3], Ls[:3]):
        card(cx, cy, w, h, rot, 0.06, hue, L, Cs, 0.97)
    card(0.98, -0.04, 0.80, 0.55, 0.30, 0.06, hues[3][0], Ls[3] - (0.06 if dark else 0.0), Cs * 0.9, 0.97)
    card(0.84, -0.11, 0.80, 0.55, 0.12, 0.06, hues[4][0], Ls[4], Cs * 0.9, 0.97)
    tone = lch(0.76, 0.04, HUE) if dark else lch(0.45, 0.05, HUE)
    place_mark(img, c, tone, 0.22 if dark else 0.20)
    return img


# Drafting
@design(6, "drafting", "Drafting", ["dark", "light"])
def d_drafting(c: Canvas, var):
    dark = var == "dark"
    if dark:
        base = hexlab(SHEET)
        ink = hexlab(DRAFT)
        img = c.fill(base)
        paint(img, lch(0.26, 0.04, HUE), 0.55 * gauss(c, 0.1, 0.35, 1.1, 0.7))
        k = 1.3
    else:
        base = hexlab(PAPER)
        ink = lch(0.50, 0.10, HUE)
        img = c.fill(base)
        paint(img, lch(0.965, 0.01, 85), 0.6 * gauss(c, 0.1, 0.35, 1.1, 0.7))
        k = 1.15
    lw = max(1.0, c.H / 2160 * 2.0)
    # Grid: minor every 1/24 H, major every 1/6 H, centred on the frame.
    for step, alpha in ((1 / 24, 0.035), (1 / 6, 0.06)):
        gx = np.abs(((c.u + 1e-6) / step + 0.5) % 1 - 0.5) * step
        gy = np.abs(((c.v - 0.5) / step + 0.5) % 1 - 0.5) * step
        paint(img, ink, k * alpha * line_alpha(gx, lw * 0.8, c))
        paint(img, ink, k * alpha * line_alpha(gy, lw * 0.8, c))
    # Compass arcs from an off-frame centre at the lower left.
    ox, oy = c.left(-0.10), 1.18
    r = np.hypot(c.u - ox, c.v - oy)
    for rad, alpha in ((0.62, 0.38), (0.80, 0.22), (1.02, 0.14)):
        paint(img, ink, k * alpha * line_alpha(r - rad, lw, c))
    ox2, oy2 = c.right(-0.25), -0.30
    r2 = np.hypot(c.u - ox2, c.v - oy2)
    for rad, alpha in ((0.55, 0.22), (0.70, 0.12)):
        paint(img, ink, k * alpha * line_alpha(r2 - rad, lw, c))
    # Radius line + ticks (a dimension) along the 0.62 arc.
    ang = math.radians(-38)
    ex, ey = ox + 0.62 * math.cos(ang), oy + 0.62 * math.sin(ang)
    dx, dy = ex - ox, ey - oy
    L = math.hypot(dx, dy)
    t = ((c.u - ox) * dx + (c.v - oy) * dy) / (L * L)
    seg = np.hypot(c.u - (ox + np.clip(t, 0, 1) * dx), c.v - (oy + np.clip(t, 0, 1) * dy))
    paint(img, ink, k * 0.45 * line_alpha(seg, lw, c))
    for tt in (0.40, 0.60, 0.80, 1.0):
        px, py = ox + tt * dx, oy + tt * dy
        nx, ny = -dy / L, dx / L
        s = ((c.u - px) * nx + (c.v - py) * ny)
        along = np.abs((c.u - px) * dx / L + (c.v - py) * dy / L)
        tick = line_alpha(along, lw, c) * (np.abs(s) < 0.010)
        paint(img, ink, k * 0.5 * tick)
    fs = max(10, int(0.0115 * c.H))
    f = font(JETBRAINS, fs)
    tx = int((ox + 0.80 * dx + 0.018) * c.H + c.W / 2)
    ty = int((oy + 0.80 * dy - 0.012) * c.H)
    m = Image.new("L", (c.W, c.H), 0)
    d = ImageDraw.Draw(m)
    d.text((tx, ty), "R 620", font=f, fill=255, anchor="ls")
    d.text((int(c.W / 2 + (c.left(0.10) + 0.030) * c.H), int(0.115 * c.H)), "ENZIMOS  ·  SHEET 01",
           font=f, fill=255, anchor="lm")
    paint(img, ink, k * 0.42 * np.asarray(m, F32) / 255)
    rx, ry = c.left(0.10), 0.115
    rr = np.hypot(c.u - rx, c.v - ry)
    reg = np.maximum(line_alpha(rr - 0.012, lw, c),
                     np.maximum(line_alpha(c.u - rx, lw, c) * (np.abs(c.v - ry) < 0.022),
                                line_alpha(c.v - ry, lw, c) * (np.abs(c.u - rx) < 0.022)))
    paint(img, hexlab(MARK) if dark else lch(0.62, 0.13, 65), 0.65 * reg)
    # Quiet the clock area a touch.
    paint(img, base, 0.45 * gauss(c, 0, 0.45, 0.42, 0.17))
    place_mark(img, c, ink, 0.30 if dark else 0.32, corner="bl", size=0.026, margin=0.05)
    return img


# Glass Folds
@design(8, "glass-folds", "Glass Folds", ["dark", "light"])
def d_glass_folds(c: Canvas, var):
    dark = var == "dark"
    if dark:
        top, bot = lch(0.16, 0.035, HUE + 8), lch(0.20, 0.050, HUE)
        sheets = [lch(0.24, 0.06, HUE + 4), lch(0.30, 0.08, HUE), lch(0.37, 0.10, HUE - 4), lch(0.45, 0.12, HUE - 8)]
        rim, shade = lch(0.80, 0.07, HUE - 10), lch(0.10, 0.03, HUE)
    else:
        top, bot = lch(0.975, 0.008, HUE), lch(0.94, 0.020, HUE)
        sheets = [lch(0.925, 0.030, HUE + 4), lch(0.89, 0.045, HUE), lch(0.85, 0.060, HUE - 4), lch(0.80, 0.075, HUE - 8)]
        rim, shade = lch(1.0, 0.0, HUE), lch(0.55, 0.05, HUE)
    img = c.fill(top)
    paint_field(img, vgrad(c, [(0, top), (1, bot)]), np.ones((c.H, 1), F32))
    # Sheet i is the region below its curve; curves rise toward the right.
    specs = [(0.78, 0.30, 1.6, 0.0), (0.84, 0.30, 1.9, 0.7), (0.90, 0.28, 2.2, 1.3), (0.96, 0.24, 2.6, 2.0)]
    for (v0, lift, fr, ph), lab in zip(specs, sheets):
        x = c.u + c.aspect / 2
        crest = v0 - lift * smooth(0.2, c.aspect + 0.2, x) ** 1.4 + 0.018 * np.sin(fr * c.u + ph)
        d = c.v - crest
        # Shadow cast above-left onto what is behind, then the sheet, then a rim.
        paint(img, shade, (0.28 if dark else 0.10) * (1 - smooth(-0.05, 0.0, d)) * smooth(-0.05, 0.0, d) ** 0.0 * np.exp(np.minimum(d, 0) / 0.025) * (d < 0))
        body = smooth(-0.8 * c.px, 0.8 * c.px, d)
        depth = np.clip(d / 0.35, 0, 1)
        sheet = np.asarray(lab, F32)
        paint(img, sheet, body * (0.90 - 0.25 * depth))
        paint(img, rim, (0.30 if dark else 0.65) * body * np.exp(-np.maximum(d, 0) / 0.006))
    tone = lch(0.82, 0.05, HUE) if dark else lch(0.45, 0.06, HUE)
    place_mark(img, c, tone, 0.18 if dark else 0.20, corner="bl")
    return img


# Graphite / Paper
@design(9, "graphite", "Graphite & Paper", ["dark", "light"], grain=2.4)
def d_graphite(c: Canvas, var):
    dark = var == "dark"
    if dark:
        base, hi, lo = lch(0.235, 0.004, HUE), lch(0.29, 0.004, HUE), lch(0.185, 0.004, HUE)
    else:
        b = hexlab(PAPER)
        base = b
        hi = b + np.array([0.025, 0, 0], F32)
        lo = b - np.array([0.045, 0, 0], F32) + np.array([0, 0.001, 0.004], F32)
    img = c.fill(base)
    paint(img, hi, 0.75 * gauss(c, -0.8, -0.1, 1.1, 0.8))
    paint(img, lo, 0.55 * gauss(c, 0.9, 1.1, 0.9, 0.6))
    # A crease running from upper right to lower right, clear of the centre:
    # one side catches light, the other falls slightly away.
    ang = math.radians(68)
    nx, ny = math.cos(ang), -math.sin(ang)
    px0, py0 = 0.48, 0.5
    s = (c.u - px0) * nx + (c.v - py0) * ny + 0.06 * np.sin(c.v * 2.2 + 0.4) + 0.05 * (c.v - 0.5) ** 2
    paint(img, hi, 0.50 * np.exp(-np.maximum(-s, 0) / 0.14) * smooth(0.002, -0.002, s))
    paint(img, lo, 0.45 * np.exp(-np.maximum(s, 0) / 0.22) * smooth(-0.002, 0.002, s))
    paint(img, lch(0.36, 0.004, HUE) if dark else lch(0.99, 0.004, 80), 0.18 * line_alpha(s, 1.2, c))
    tone = lch(0.60, 0.004, HUE) if dark else lch(0.55, 0.01, 70)
    place_mark(img, c, tone, 0.35)
    return img


def drawn(c: Canvas, picture, tone, strength, corner="br"):
    """A picture from drawings.py or loops.py with the mark on it."""
    rgb = picture(c.W, c.H)
    if isinstance(rgb, str):
        png = subprocess.run(["rsvg-convert"], input=rgb.encode(), check=True, capture_output=True).stdout
        with Image.open(io.BytesIO(png)) as im:
            rgb = unstep(np.asarray(im.convert("RGB"), F32) / 255)
    img = lin2lab(s2l(rgb))
    place_mark(img, c, tone, strength, corner=corner)
    return img


# One file each, shown in both appearances.
@design(10, "lemons", "Lemons", ["light"], **DRAWN)
def d_lemons(c: Canvas, var):
    return drawn(c, drawings.lemons, lch(0.45, 0.07, 215), 0.26)


@design(11, "lagoon", "Lagoon", ["light"], **FAINT)
def d_lagoon(c: Canvas, var):
    return drawn(c, drawings.lagoon, lch(0.35, 0.09, 250), 0.26)


@design(12, "retro", "Retro", ["light"], **DRAWN)
def d_retro(c: Canvas, var):
    return drawn(c, drawings.retro, lch(0.45, 0.07, 55), 0.26, corner="bl")


@design(13, "silk", "Silk", ["light"], **FAINT)
def d_silk(c: Canvas, var):
    return drawn(c, drawings.silk, lch(0.32, 0.12, 290), 0.26)


@design(14, "tulips", "Tulips", ["light"], **DRAWN)
def d_tulips(c: Canvas, var):
    return drawn(c, drawings.tulips, lch(0.38, 0.12, 5), 0.26)


@design(15, "atoll", "Atoll", ["light"], **FAINT)
def d_atoll(c: Canvas, var):
    return drawn(c, lambda w, h: loops.atoll(w, h, 0), lch(0.35, 0.08, 210), 0.26, corner="bl")


@design(16, "tiles", "Tiles", ["light"], **DRAWN)
def d_tiles(c: Canvas, var):
    return drawn(c, lambda w, h: loops.tiles(w, h, 0), lch(0.45, 0.07, 255), 0.26,
                 corner=loops.tile_mark(c.W, c.H, 0))


def save_sharp(im, path):
    """WebP without its deblocking filter, which smears straight edges on the 16-pixel grid. Pillow cannot turn it off."""
    subprocess.run(["magick", "-size", f"{im.width}x{im.height}", "-depth", "8", "rgb:-", "-quality", "90",
                    "-define", "webp:method=6", "-define", "webp:filter-strength=0", str(path)],
                   input=im.tobytes(), check=True)


# One picture per desktop: drawing, mark tone and mark corner on desktops 1 to 6.
SIDES = ("br", "bl") * 3
LOOPS = {
    "lagoon": (loops.lagoon, [(0.35, 0.09, 250), (0.33, 0.10, 262), (0.34, 0.11, 280), (0.33, 0.09, 240),
                              (0.36, 0.08, 195), (0.37, 0.08, 220)], SIDES),
    "silk": (loops.silk, [(0.32, 0.12, 290), (0.36, 0.13, 335), (0.40, 0.11, 40), (0.38, 0.13, 350),
                          (0.32, 0.12, 280), (0.34, 0.12, 300)], SIDES),
    "lemons": (loops.lemons, [(0.45, 0.07, 215), (0.45, 0.10, 15), (0.45, 0.07, 160), (0.45, 0.07, 70),
                              (0.42, 0.08, 295), (0.45, 0.08, 50)], ("br",) * 6),
    "retro": (loops.retro, [(0.45, 0.07, 55)] * 6, ("bl", "br") * 3),
    "atoll": (loops.atoll, [(0.35, 0.08, 210), (0.42, 0.07, 60), (0.42, 0.09, 20), (0.42, 0.09, 40),
                            (0.42, 0.09, 50), (0.33, 0.08, 210)], ("bl", "bl", "br", "br", "bl", "br")),
    "tiles": (loops.tiles, [(0.45, 0.07, 255), (0.45, 0.10, 25), (0.45, 0.07, 165), (0.45, 0.10, 350),
                            (0.45, 0.09, 65), (0.45, 0.10, 265)], ("br",) * 6),
}
# These drawings hold up when scaled, so the rarer shapes are smaller.
LOOP_SIZES = {"16x9": FULL, "16x10": (3840, 2400), "3x2": (3840, 2560), "4x3": (2560, 1920), "9x16": (1440, 2560)}


def make_loop(slug, output, aspects):
    """<set>-<desktop>.webp, with the screen shape before the suffix where it is not 16:9."""
    picture, tones, corners = LOOPS[slug]
    color = 0.0 if slug in ("lemons", "retro", "tiles") else FAINT["color"]  # those are flat colours
    output.mkdir(parents=True, exist_ok=True)
    for aspect in aspects:
        size = LOOP_SIZES[aspect]
        for desktop, (tone, corner) in enumerate(zip(tones, corners)):
            if aspect == "9x16" and corners is SIDES and desktop == 0:
                corner = "bl"  # a wave runs through the other corner
            if aspect == "9x16" and slug == "atoll" and desktop == 2:
                corner = "bl"  # a shore runs through the other corner
            if slug == "tiles":
                corner = loops.tile_mark(*size, desktop)
            lab = drawn(Canvas(*size), lambda w, h: picture(w, h, desktop), lch(*tone), 0.26, corner=corner)
            shape = "" if aspect == "16x9" else f"-{aspect}"
            im = Image.fromarray(finish(lab, 2000 + desktop, DRAWN["grain"], color))
            path = output / f"enzimos-{slug}-{desktop + 1}{shape}.webp"
            if slug == "tiles":
                save_sharp(im, path)
            else:
                im.save(path, **DRAWN["webp"])


def make_loop_tile(slug, output):
    """The picture chooser's tile: desktop 1, a clear gap and the start of desktop 2."""
    pair = [Image.open(output / f"enzimos-{slug}-{n}.webp").convert("RGB") for n in (1, 2)]
    width, height, gap, split = 960, 400, 8, 672
    zoom, cut = {"lemons": (0.2258, 0.45), "retro": (0.28, 1)}.get(slug, (0.28, 0.45))
    first, second = (im.resize((round(im.width * zoom), round(im.height * zoom)), Image.LANCZOS) for im in pair)
    top = round((first.height - height) * cut)
    tile = Image.new("RGBA", (width, height))
    tile.paste(first.crop((first.width - split + gap // 2, top, first.width, top + height)), (0, 0))
    tile.paste(second.crop((0, top, width - split - gap // 2, top + height)), (split + gap // 2, 0))
    tile.save(output / f"enzimos-{slug}-tile.webp", quality=88, method=6)


def render(d, var, size):
    c = Canvas(*size)
    lab = d["fn"](c, var)
    seed = d["num"] * 100 + (1 if var == "light" else 0)
    return Image.fromarray(finish(lab, seed, d["grain"], d["color"]))


def main():
    parser = argparse.ArgumentParser(description="Render the bundled still wallpapers")
    parser.add_argument("output", type=Path)
    parser.add_argument("--only", type=int, nargs="*")
    parser.add_argument("--aspects", nargs="*", choices=["16x9", *ASPECTS], default=["16x9", *ASPECTS])
    parser.add_argument("--loops", nargs="+", choices=LOOPS, help="draw these per-desktop sets instead")
    parser.add_argument("--label", help="release label beside the mark, such as Alpha")
    parser.add_argument("--label-style", choices=["inline", "stacked"], default="inline")
    args = parser.parse_args()
    global LABEL, LABEL_STYLE
    LABEL, LABEL_STYLE = args.label, args.label_style
    args.output.mkdir(parents=True, exist_ok=True)
    if args.loops:
        for slug in args.loops:
            make_loop(slug, args.output / "desktops", [a for a in args.aspects if a in LOOP_SIZES])
            if "16x9" in args.aspects:
                make_loop_tile(slug, args.output / "desktops")
        return
    for d in DESIGNS:
        if args.only and d["num"] not in args.only:
            continue
        for var in d["variants"]:
            name = f"enzimos-{d['slug']}" + (f"-{var}" if len(d["variants"]) > 1 else "")
            for aspect in args.aspects:
                started = time.time()
                if aspect == "16x9":
                    im = render(d, var, FULL)
                    path = args.output / f"{name}.webp"
                    if d["slug"] == "graphite" and var == "dark":
                        im.resize((1920, 1080), Image.LANCZOS).save(args.output / "wallpaper.png", optimize=True)
                else:
                    (args.output / "aspects").mkdir(exist_ok=True)
                    im = render(d, var, ASPECTS[aspect])
                    path = args.output / "aspects" / f"{name}-{aspect}.webp"
                if d["slug"] == "tiles":
                    save_sharp(im, path)
                else:
                    im.save(path, **d["webp"])
                print(f"{name} {aspect}: {time.time() - started:.1f}s", flush=True)


if __name__ == "__main__":
    sys.exit(main())
