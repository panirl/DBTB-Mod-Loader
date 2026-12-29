#!/usr/bin/env python3
"""Draw the DBTB Mod Loader icon: a glossy blue dragon ball with four black
stars (Black Star Dragon Ball style). Produces assets/icon.png and a
multi-resolution assets/icon.ico for the Windows executable."""
from __future__ import annotations

import math
import os

from PIL import Image, ImageDraw, ImageFilter

SIZE = 1024
SS = 2  # supersample factor
W = SIZE * SS
CX = CY = W // 2
R = int(W * 0.455)


def lerp(a, b, t):
    return a + (b - a) * t


def mix(c1, c2, t):
    return tuple(int(round(lerp(c1[i], c2[i], t))) for i in range(3))


def radial_sphere() -> Image.Image:
    """A radial-gradient sphere with a soft rim and a glossy highlight."""
    img = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    # Outer glow
    for i in range(24, 0, -1):
        rr = R + i * 3
        alpha = int(10 * (24 - i) / 24)
        d.ellipse((CX - rr, CY - rr, CX + rr, CY + rr), fill=(10, 40, 110, alpha))
    # Main sphere: concentric rings, light source at upper-left.
    inner = (196, 232, 255)
    mid = (40, 120, 235)
    outer = (5, 28, 105)
    lx, ly = CX - R * 0.42, CY - R * 0.48
    dx, dy = (CX - lx), (CY - ly)
    ang = math.atan2(dy, dx)
    for i in range(R, 0, -1):
        t = i / R  # 0 center -> 1 edge
        light = 0.22 * (1 - t) * (1 + math.cos(ang))
        if t < 0.55:
            c = mix(inner, mid, t / 0.55)
        else:
            c = mix(mid, outer, (t - 0.55) / 0.45)
        c = mix(c, (235, 248, 255), max(0.0, light * 0.5))
        d.ellipse((CX - i, CY - i, CX + i, CY + i), fill=(*c, 255))
    # subtle equator sheen
    sheen = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    sd = ImageDraw.Draw(sheen)
    sd.ellipse((CX - R * 0.92, CY - R * 0.45, CX + R * 0.92, CY + R * 0.25),
               fill=(255, 255, 255, 22))
    sheen = sheen.filter(ImageFilter.GaussianBlur(SS * 18))
    img = Image.alpha_composite(img, sheen)
    # glossy highlight, upper-left
    hi = Image.new("RGBA", (W, W), (0, 0, 0, 0))
    hd = ImageDraw.Draw(hi)
    hd.ellipse((CX - R * 0.62, CY - R * 0.72, CX - R * 0.02, CY - R * 0.18),
               fill=(255, 255, 255, 150))
    hd.ellipse((CX - R * 0.52, CY - R * 0.66, CX - R * 0.10, CY - R * 0.28),
               fill=(255, 255, 255, 190))
    hi = hi.filter(ImageFilter.GaussianBlur(SS * 7))
    img = Image.alpha_composite(img, hi)
    # rim
    d = ImageDraw.Draw(img)
    for i in range(6):
        rr = R - i
        d.arc((CX - rr, CY - rr, CX + rr, CY + rr), 0, 360,
              fill=(6, 25, 78, 120 - i * 15), width=SS * 2)
    return img


def star_points(cx, cy, outer, inner, n=5, rotation=-math.pi / 2):
    pts = []
    for i in range(n * 2):
        r = outer if i % 2 == 0 else inner
        a = rotation + i * math.pi / n
        pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    return pts


def draw_star(img: Image.Image, cx, cy, radius):
    # soft shadow
    sh = Image.new("RGBA", img.size, (0, 0, 0, 0))
    sd = ImageDraw.Draw(sh)
    off = int(radius * 0.10)
    sd.polygon(star_points(cx + off, cy + off, radius, radius * 0.42),
               fill=(0, 0, 0, 120))
    sh = sh.filter(ImageFilter.GaussianBlur(SS * 3))
    img.alpha_composite(sh)
    d = ImageDraw.Draw(img)
    d.polygon(star_points(cx, cy, radius, radius * 0.42), fill=(8, 8, 12, 255))
    # tiny inner highlight to keep the black star readable
    d.polygon(star_points(cx, cy, radius * 0.62, radius * 0.26),
              fill=(28, 28, 34, 255))


def main():
    here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out_dir = os.path.join(here, "assets")
    os.makedirs(out_dir, exist_ok=True)

    ball = radial_sphere()
    # Four black stars in a diamond (top, left, right, bottom).
    star_r = int(R * 0.155)
    orbit = int(R * 0.46)
    for ang in (-math.pi / 2, math.pi, 0, math.pi / 2):
        cx = int(CX + orbit * math.cos(ang))
        cy = int(CY + orbit * math.sin(ang))
        draw_star(ball, cx, cy, star_r)

    # Downscale with high quality for antialiasing.
    small = ball.resize((256, 256), Image.LANCZOS)
    small.save(os.path.join(out_dir, "icon.png"), "PNG", optimize=True)

    ico = ball.resize((256, 256), Image.LANCZOS)
    ico.save(
        os.path.join(out_dir, "icon.ico"),
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print("wrote", os.path.join(out_dir, "icon.png"), "and icon.ico")


if __name__ == "__main__":
    main()
