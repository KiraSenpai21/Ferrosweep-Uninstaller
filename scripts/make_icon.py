"""Draw the Ferrosweep icon: a white broom mid-sweep, with a sparkle, on an
orange rounded square.

Writes assets/icon.png (256 px, the window icon) and assets/ferrosweep.ico
(16-256 px, embedded in the .exe files). Small sizes get a simplified,
bolder drawing so they stay readable.

    python3 scripts/make_icon.py
"""

import math
import os
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

SS = 1024  # drawing resolution; everything is scaled down from this
TOP_LEFT = (0xF2, 0x8C, 0x40)
BOTTOM_RIGHT = (0xB5, 0x44, 0x18)
WHITE = (255, 255, 255, 255)


def rounded_mask(size, radius):
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle((0, 0, size - 1, size - 1), radius, fill=255)
    return m


def background(margin):
    """Diagonal orange gradient in a rounded square."""
    inner = SS - 2 * margin
    grad = Image.new("RGBA", (inner, inner))
    px = grad.load()
    for y in range(inner):
        for x in range(inner):
            t = (x + y) / (2 * (inner - 1))
            px[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(TOP_LEFT, BOTTOM_RIGHT)) + (255,)
    img = Image.new("RGBA", (SS, SS), (0, 0, 0, 0))
    img.paste(grad, (margin, margin), rounded_mask(inner, int(inner * 0.22)))
    return img


def transform(points, angle_deg, cx, cy, scale=1.0):
    a = math.radians(angle_deg)
    c, s = math.cos(a), math.sin(a)
    return [(cx + scale * (x * c - y * s), cy + scale * (x * s + y * c)) for x, y in points]


def rect(x0, y0, x1, y1):
    return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]


def broom(draw, cx, cy, angle, scale, bold, cut_color):
    """Broom drawn upright around (0, 0), then rotated and placed."""
    t = lambda pts: transform(pts, angle, cx, cy, scale)
    handle_w = 54 if not bold else 74
    # Handle with a rounded end.
    draw.polygon(t(rect(-handle_w / 2, -400, handle_w / 2, 40)), fill=WHITE)
    (ex, ey), = t([(0, -400)])
    r = handle_w / 2 * scale
    draw.ellipse((ex - r, ey - r, ex + r, ey + r), fill=WHITE)
    # Ferrule.
    draw.polygon(t(rect(-95, 30, 95, 92)), fill=WHITE)
    # Bristles: a flared head with slits between the bristle bundles.
    head = [(-115, 112), (115, 112), (200, 390), (-200, 390)]
    draw.polygon(t(head), fill=WHITE)
    slits = 2 if bold else 3
    width = 24 if bold else 18
    for i in range(1, slits + 1):
        f = i / (slits + 1) * 2 - 1  # -1..1 across the head
        top_x, bot_x = f * 115 * 0.75, f * 200 * 0.9
        draw.polygon(
            t([(top_x - width / 2, 215), (top_x + width / 2, 215), (bot_x + width / 2, 395), (bot_x - width / 2, 395)]),
            fill=cut_color,
        )


def sparkle(draw, cx, cy, r):
    """Four-pointed star."""
    pts = []
    for i in range(8):
        ang = math.radians(i * 45 - 90)
        rr = r if i % 2 == 0 else r * 0.28
        pts.append((cx + rr * math.cos(ang), cy + rr * math.sin(ang)))
    draw.polygon(pts, fill=WHITE)


def render(size):
    small = size <= 32
    margin = 40 if small else 64
    img = background(margin)

    # The broom goes on its own layer; the bristle slits are drawn
    # transparent so the background shows through them.
    shape = Image.new("RGBA", (SS, SS), (0, 0, 0, 0))
    d = ImageDraw.Draw(shape)
    angle, scale = 38, (1.0 if small else 0.92)
    cut = (0, 0, 0, 0)
    broom(d, 560, 470, angle, scale, small, cut)
    if not small:
        sparkle(d, 300, 300, 110)
        sparkle(d, 395, 205, 52)
    if size >= 48:  # soft shadow for depth
        alpha = shape.getchannel("A").filter(ImageFilter.GaussianBlur(18))
        shadow = Image.new("RGBA", (SS, SS), (60, 20, 0, 0))
        shadow.putalpha(alpha.point(lambda a: a * 0.35))
        img.alpha_composite(shadow, (0, 14))
    img.alpha_composite(shape)
    return img.resize((size, size), Image.LANCZOS)


def main():
    out = Path(__file__).resolve().parent.parent / "assets"
    out.mkdir(exist_ok=True)
    sizes = [256, 128, 64, 48, 40, 32, 24, 20, 16]
    images = {s: render(s) for s in sizes}
    images[256].save(out / "icon.png")
    images[256].save(
        out / "ferrosweep.ico",
        format="ICO",
        sizes=[(s, s) for s in sizes],
        append_images=[images[s] for s in sizes[1:]],
    )
    # Optional preview sheet of every size: PREVIEW=path/to/sheet.png
    preview = os.environ.get("PREVIEW")
    if not preview:
        print("wrote", out / "icon.png", out / "ferrosweep.ico")
        return
    sheet = Image.new("RGBA", (sum(sizes) + 10 * len(sizes) + 10, 276), (40, 40, 40, 255))
    x = 10
    for s in sizes:
        sheet.alpha_composite(images[s], (x, 10))
        x += s + 10
    sheet.save(preview)
    print("wrote", out / "icon.png", out / "ferrosweep.ico")


if __name__ == "__main__":
    main()
