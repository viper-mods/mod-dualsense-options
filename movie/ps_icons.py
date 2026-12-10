#!/usr/bin/env python3
"""Draws PlayStation (PS5 Monochrome & PS4 Classic Colors) button glyphs as `Main_Button_<id>.png`.

IDs start at 200 so they never collide with GTA VI's native Xbox icons (0..50) or
viper-kbm's Keyboard & Mouse keycaps (100..199):
  200..203: PS5 Monochrome face buttons (Cross, Circle, Square, Triangle)
  204..207: Bumpers & Triggers (L1, L2, R1, R2)
  208..209: Stick Clicks (L3, R3)
  210..211: System buttons (Touchpad, Options)
  220..223: PS4 Classic Color face buttons (Blue Cross, Red Circle, Pink Square, Green Triangle)

Usage: ps_icons.py <out dir>
"""
import json
import math
import os
import sys

from PIL import Image, ImageDraw, ImageFont

ART_SCALE = 2  # PNG pixels per icon unit (assemble.py maps them back to 64x64 icon units)
SS = 4         # supersampling factor
K = ART_SCALE * SS

HERE = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(HERE, "fonts")

# Palette matching GTA VI's native flat high-contrast HUD glyphs
INK = (20, 22, 27, 255)
FACE_TOP = (255, 255, 255, 255)
FACE_BOTTOM = (224, 228, 236, 255)
SKIRT = (140, 146, 160, 255)
RING_SUBTLE = (156, 162, 176, 255)
HILITE = (255, 255, 255, 255)

# PS4 Classic DualShock dark disc + iconic PlayStation symbol colors
PS4_RIM = (244, 246, 252, 255)
PS4_FACE_TOP = (44, 48, 58, 255)
PS4_FACE_BOTTOM = (22, 24, 31, 255)
PS4_BLUE = (114, 166, 255, 255)   # Cross
PS4_RED = (255, 102, 102, 255)    # Circle
PS4_PINK = (245, 142, 186, 255)   # Square
PS4_GREEN = (64, 218, 164, 255)   # Triangle

OUTLINE = 2.3
# Extra opaque INK bleed outside OUTLINE so the vector DefineShape silhouette clip
# samples 100% opaque texels right up to its anti-aliased edge (preventing any
# semi-transparent halo or black-box artifact in Scaleform's Pressed state).
BLEED = 1.1


def font(name, size):
    return ImageFont.truetype(os.path.join(FONTS, name), max(1, round(size * K)))


def u(v):
    return round(v * K)


class Canvas:
    def __init__(self, w=64, h=64):
        self.w, self.h = w, h
        self.im = Image.new("RGBA", (u(w), u(h)), (0, 0, 0, 0))
        self.d = ImageDraw.Draw(self.im)

    def circle(self, cx, cy, r, fill):
        self.d.ellipse([u(cx - r), u(cy - r), u(cx + r), u(cy + r)], fill=fill)

    def gradient_circle(self, cx, cy, r, top, bottom):
        mask = Image.new("L", self.im.size, 0)
        ImageDraw.Draw(mask).ellipse([u(cx - r), u(cy - r), u(cx + r), u(cy + r)], fill=255)
        self._paste_vgrad(mask, cy - r, cy + r, top, bottom)

    def rrect(self, x0, y0, x1, y1, r, fill):
        self.d.rounded_rectangle([u(x0), u(y0), u(x1), u(y1)], radius=u(r), fill=fill)

    def gradient_rrect(self, x0, y0, x1, y1, r, top, bottom):
        mask = Image.new("L", self.im.size, 0)
        ImageDraw.Draw(mask).rounded_rectangle([u(x0), u(y0), u(x1), u(y1)], radius=u(r), fill=255)
        self._paste_vgrad(mask, y0, y1, top, bottom)

    def _paste_vgrad(self, mask, y0, y1, top, bottom):
        grad = Image.new("RGBA", self.im.size)
        gd = ImageDraw.Draw(grad)
        a, b = u(y0), u(y1)
        span = max(1, b - a)
        for y in range(a, b + 1):
            t = (y - a) / span
            col = tuple(round(top[i] + (bottom[i] - top[i]) * t) for i in range(4))
            gd.line([(0, y), (self.im.size[0], y)], fill=col)
        self.im.paste(grad, (0, 0), mask)

    def thick_segment(self, x0, y0, x1, y1, width, fill, round_caps=True):
        """Draws a crisp anti-aliased thick segment using polygon + optional round endcaps."""
        dx, dy = x1 - x0, y1 - y0
        length = math.hypot(dx, dy)
        if length < 1e-6:
            return
        nx, ny = -dy / length * (width / 2), dx / length * (width / 2)
        pts = [
            (u(x0 + nx), u(y0 + ny)),
            (u(x1 + nx), u(y1 + ny)),
            (u(x1 - nx), u(y1 - ny)),
            (u(x0 - nx), u(y0 - ny)),
        ]
        self.d.polygon(pts, fill=fill)
        if round_caps:
            r = width / 2
            self.circle(x0, y0, r, fill)
            self.circle(x1, y1, r, fill)

    def text(self, cx, cy, s, fnt, fill=INK, tracking=0.0):
        cap = fnt.getbbox("H")
        widths = [fnt.getlength(c) for c in s]
        total = sum(widths) + u(tracking) * (len(s) - 1)
        x = u(cx) - total / 2
        y = u(cy) - (cap[1] + cap[3]) / 2
        for ch, w in zip(s, widths):
            self.d.text((x, y), ch, font=fnt, fill=fill)
            x += w + u(tracking)

    def done(self):
        im = self.im.convert("RGBa")
        im = im.resize((self.w * ART_SCALE, self.h * ART_SCALE), Image.LANCZOS)
        return im.convert("RGBA")


# --- PlayStation Symbols ---------------------------------------------------------------------------

def draw_cross(c, cx, cy, color, size=10.6, stroke=4.8):
    c.thick_segment(cx - size, cy - size, cx + size, cy + size, stroke, color, round_caps=True)
    c.thick_segment(cx - size, cy + size, cx + size, cy - size, stroke, color, round_caps=True)


def draw_circle_sym(c, cx, cy, color, outer_r=13.2, stroke=4.7):
    # Draw crisp ring via temporary mask so inner hole reveals underlying gradient cleanly.
    ring = Image.new("L", c.im.size, 0)
    rd = ImageDraw.Draw(ring)
    rd.ellipse([u(cx - outer_r), u(cy - outer_r), u(cx + outer_r), u(cy + outer_r)], fill=255)
    inner_r = outer_r - stroke
    rd.ellipse([u(cx - inner_r), u(cy - inner_r), u(cx + inner_r), u(cy + inner_r)], fill=0)
    c.im.paste(Image.new("RGBA", c.im.size, color), (0, 0), ring)


def draw_square_sym(c, cx, cy, color, half=11.0, stroke=4.6):
    # Hollow square with crisp outer corners and subtle 1.0u rounding
    ring = Image.new("L", c.im.size, 0)
    rd = ImageDraw.Draw(ring)
    rd.rounded_rectangle(
        [u(cx - half), u(cy - half), u(cx + half), u(cy + half)],
        radius=u(1.4),
        fill=255,
    )
    ih = half - stroke
    rd.rectangle([u(cx - ih), u(cy - ih), u(cx + ih), u(cy + ih)], fill=0)
    c.im.paste(Image.new("RGBA", c.im.size, color), (0, 0), ring)


def draw_triangle_sym(c, cx, cy, color, radius=14.4, stroke=4.5):
    # Equilateral triangle optically centered inside the circular button
    oy = cy + 2.0
    angles = [-90, 30, 150]
    verts = [(cx + radius * math.cos(math.radians(a)), oy + radius * math.sin(math.radians(a))) for a in angles]
    for i in range(3):
        x0, y0 = verts[i]
        x1, y1 = verts[(i + 1) % 3]
        c.thick_segment(x0, y0, x1, y1, stroke, color, round_caps=True)


# --- Button Silhouettes ----------------------------------------------------------------------------

def face_ps5(symbol_fn):
    c = Canvas(64, 64)
    cx, cy, r = 32.0, 32.0, 26.2
    c.circle(cx, cy, r + OUTLINE + BLEED, INK)
    c.circle(cx, cy, r, SKIRT)
    c.gradient_circle(cx, cy - 0.8, r - 0.4, FACE_TOP, FACE_BOTTOM)
    symbol_fn(c, cx, cy - 0.6, INK)
    return c.done(), {"kind": "circle", "cx": cx, "cy": cy, "r": r + OUTLINE}


def face_ps4(symbol_fn, color):
    c = Canvas(64, 64)
    cx, cy, r = 32.0, 32.0, 26.6
    # Dark outer halo + crisp white rim + dark charcoal DualShock cap
    c.circle(cx, cy, r + OUTLINE + BLEED, INK)
    c.circle(cx, cy, r, PS4_RIM)
    c.gradient_circle(cx, cy, r - 2.3, PS4_FACE_TOP, PS4_FACE_BOTTOM)
    symbol_fn(c, cx, cy, color)
    return c.done(), {"kind": "circle", "cx": cx, "cy": cy, "r": r + OUTLINE}


def bumper(label):
    """L1 / R1 bumper pill silhouette."""
    c = Canvas(64, 64)
    x0, y0, x1, y1, r = 4.5, 13.5, 59.5, 50.5, 13.5
    o = OUTLINE + BLEED
    c.rrect(x0 - o, y0 - o, x1 + o, y1 + o, r + o, INK)
    c.rrect(x0, y0, x1, y1, r, SKIRT)
    c.gradient_rrect(x0, y0, x1, y1 - 3.0, r, FACE_TOP, FACE_BOTTOM)
    c.rrect(x0 + 10, y0 + 0.8, x1 - 10, y0 + 1.8, 0.5, HILITE)
    c.text(32.0, 30.8, label, font("Barlow-ExtraBold.ttf", 25.0), fill=INK, tracking=0.4)
    shape = {
        "kind": "rrect",
        "x0": x0 - OUTLINE,
        "y0": y0 - OUTLINE,
        "x1": x1 + OUTLINE,
        "y1": y1 + OUTLINE,
        "r": r + OUTLINE,
    }
    return c.done(), shape


def trigger(label):
    """L2 / R2 trigger shield silhouette."""
    c = Canvas(64, 64)
    x0, y0, x1, y1, r = 7.5, 7.0, 56.5, 57.0, 13.0
    o = OUTLINE + BLEED
    c.rrect(x0 - o, y0 - o, x1 + o, y1 + o, r + o, INK)
    c.rrect(x0, y0, x1, y1, r, SKIRT)
    c.gradient_rrect(x0, y0, x1, y1 - 3.2, r, FACE_TOP, FACE_BOTTOM)
    # Subtle trigger top ridge
    c.rrect(x0 + 8.0, y0 + 5.0, x1 - 8.0, y0 + 7.4, 1.2, RING_SUBTLE)
    c.text(32.0, 34.5, label, font("Barlow-ExtraBold.ttf", 26.0), fill=INK, tracking=0.4)
    shape = {
        "kind": "rrect",
        "x0": x0 - OUTLINE,
        "y0": y0 - OUTLINE,
        "x1": x1 + OUTLINE,
        "y1": y1 + OUTLINE,
        "r": r + OUTLINE,
    }
    return c.done(), shape


def stick_click(label):
    """L3 / R3 circular thumbstick cap with subtle concave grip ring."""
    c = Canvas(64, 64)
    cx, cy, r = 32.0, 32.0, 26.2
    c.circle(cx, cy, r + OUTLINE + BLEED, INK)
    c.circle(cx, cy, r, SKIRT)
    c.gradient_circle(cx, cy - 0.8, r - 0.4, FACE_TOP, FACE_BOTTOM)
    # Subtle concentric thumbstick rim
    ring = Image.new("L", c.im.size, 0)
    rd = ImageDraw.Draw(ring)
    r_out, r_in = 22.2, 20.0
    rd.ellipse([u(cx - r_out), u(cy - 0.8 - r_out), u(cx + r_out), u(cy - 0.8 + r_out)], fill=255)
    rd.ellipse([u(cx - r_in), u(cy - 0.8 - r_in), u(cx + r_in), u(cy - 0.8 + r_in)], fill=0)
    c.im.paste(Image.new("RGBA", c.im.size, RING_SUBTLE), (0, 0), ring)
    c.text(cx, cy - 0.6, label, font("Barlow-ExtraBold.ttf", 24.5), fill=INK, tracking=0.3)
    return c.done(), {"kind": "circle", "cx": cx, "cy": cy, "r": r + OUTLINE}


def touchpad():
    """DualSense / DualShock touchpad icon with light-bar accent & tactile micro-dots."""
    c = Canvas(64, 64)
    x0, y0, x1, y1, r = 4.5, 13.0, 59.5, 51.0, 8.5
    o = OUTLINE + BLEED
    c.rrect(x0 - o, y0 - o, x1 + o, y1 + o, r + o, INK)
    c.rrect(x0, y0, x1, y1, r, SKIRT)
    c.gradient_rrect(x0, y0, x1, y1 - 3.0, r, FACE_TOP, FACE_BOTTOM)
    # Iconic top light bar strip
    c.rrect(12.0, 17.5, 52.0, 21.5, 2.0, INK)
    # Subtle 3x2 tactile dot grid in lower touchpad surface
    for gx in (21.5, 32.0, 42.5):
        for gy in (30.5, 39.0):
            c.circle(gx, gy, 2.3, INK)
    shape = {
        "kind": "rrect",
        "x0": x0 - OUTLINE,
        "y0": y0 - OUTLINE,
        "x1": x1 + OUTLINE,
        "y1": y1 + OUTLINE,
        "r": r + OUTLINE,
    }
    return c.done(), shape


def options():
    """PlayStation Options button (vertical pill with 3 crisp horizontal bars)."""
    c = Canvas(64, 64)
    x0, y0, x1, y1, r = 13.0, 7.5, 51.0, 56.5, 14.5
    o = OUTLINE + BLEED
    c.rrect(x0 - o, y0 - o, x1 + o, y1 + o, r + o, INK)
    c.rrect(x0, y0, x1, y1, r, SKIRT)
    c.gradient_rrect(x0, y0, x1, y1 - 3.0, r, FACE_TOP, FACE_BOTTOM)
    # Three crisp horizontal menu lines
    for by in (22.0, 30.8, 39.6):
        c.rrect(21.0, by - 2.1, 43.0, by + 2.1, 2.1, INK)
    shape = {
        "kind": "rrect",
        "x0": x0 - OUTLINE,
        "y0": y0 - OUTLINE,
        "x1": x1 + OUTLINE,
        "y1": y1 + OUTLINE,
        "r": r + OUTLINE,
    }
    return c.done(), shape


def build():
    return {
        # PS5 Monochrome face buttons
        200: face_ps5(draw_cross),
        201: face_ps5(draw_circle_sym),
        202: face_ps5(draw_square_sym),
        203: face_ps5(draw_triangle_sym),
        # Shoulder / trigger / stick / system buttons (shared across PS5 & PS4)
        204: bumper("L1"),
        205: trigger("L2"),
        206: bumper("R1"),
        207: trigger("R2"),
        208: stick_click("L3"),
        209: stick_click("R3"),
        210: touchpad(),
        211: options(),
        # PS4 Classic Color face buttons
        220: face_ps4(draw_cross, PS4_BLUE),
        221: face_ps4(draw_circle_sym, PS4_RED),
        222: face_ps4(draw_square_sym, PS4_PINK),
        223: face_ps4(draw_triangle_sym, PS4_GREEN),
    }


def main(out):
    os.makedirs(out, exist_ok=True)
    shapes = {}
    for bid, (im, shape) in sorted(build().items()):
        name = f"Main_Button_{bid}"
        im.save(os.path.join(out, f"{name}.png"), optimize=True)
        shapes[name] = shape
    with open(os.path.join(out, "shapes.json"), "w", encoding="utf-8") as f:
        json.dump(shapes, f, indent=2, sort_keys=True)


if __name__ == "__main__":
    main(sys.argv[1])
