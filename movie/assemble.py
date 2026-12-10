"""Finishes the PlayStation icon movie: adds every icon as a timeline symbol, the way the game's
own input_icons.gfx holds its Xbox icons, and makes ViperDsxIconsRoot the movie's root.

Re-exports the game's UI art (GAME_EXPORTS) from "input_icons_dsx_next.gfx" so both standalone
loading and chaining on top of viper_kbm work seamlessly.

Usage: python3 assemble.py haxe.swf art_dir out.swf root.Class (needs Pillow)."""
import glob, json, math, os, sys, zlib
from PIL import Image

PKG = "platform_xbsx.input_icons."

# The UI art the game's input_icons.gfx exports (checkboxes, slider nubs, ...), which the game's
# menus import from "input_icons.gfx". This movie imports them from "input_icons_dsx_next.gfx"
# (which resolves to either viper_kbm's movie or the game's own movie) and re-exports them.
GAME_EXPORTS = [
    "headset_disabled", "tab_group_overflow", "meter_nub_fitness", "headset_on", "headset_off",
    "checkbox_tick", "checkbox_cross", "alert_halo", "slider_nub", "confirm_arrow", "star", "cross",
    "check", "arrow", "lock", "stepper",
]
REEXPORT_ID = 0x7000
ART_SCALE = 2


def tag(code, body):
    if len(body) < 63:
        return (code << 6 | len(body)).to_bytes(2, "little") + body
    return (code << 6 | 63).to_bytes(2, "little") + len(body).to_bytes(4, "little") + body


class Bits:
    def __init__(self):
        self.out, self.acc, self.n = bytearray(), 0, 0

    def ub(self, nbits, v):
        for i in range(nbits - 1, -1, -1):
            self.acc = (self.acc << 1) | ((v >> i) & 1)
            self.n += 1
            if self.n == 8:
                self.out.append(self.acc)
                self.acc, self.n = 0, 0

    def sb(self, nbits, v):
        self.ub(nbits, v & ((1 << nbits) - 1))

    def align(self):
        if self.n:
            self.ub(8 - self.n, 0)
        return bytes(self.out)


def nbits_signed(*vals):
    return max(max(abs(v).bit_length() + 1 for v in vals), 1)


def rect(bits, x0, x1, y0, y1):
    n = nbits_signed(x0, x1, y0, y1)
    bits.ub(5, n)
    for v in (x0, x1, y0, y1):
        bits.sb(n, v)


def bitmap_tag(cid, path):
    im = Image.open(path).convert("RGBA")
    w, h = im.size
    px = bytearray()
    for r, g, b, a in im.getdata():
        px += bytes((a, r * a // 255, g * a // 255, b * a // 255))
    body = cid.to_bytes(2, "little") + bytes([5]) + w.to_bytes(2, "little") + h.to_bytes(2, "little") \
        + zlib.compress(bytes(px), 9)
    return tag(36, body), w, h


def silhouette_polygon(shape_spec):
    """Returns a closed clockwise polygon in SWF twips (1 icon unit = 20 twips) matching the
    button's exact outer silhouette (circle or rounded rectangle).

    Using the button's true vector silhouette instead of a full 64x64 square ensures Scaleform's
    Pressed state (ColorTransform / BlendMode / vector mask) never renders an opaque black box
    around the circular/pill button."""
    pts = []
    if shape_spec["kind"] == "circle":
        cx = shape_spec["cx"] * 20.0
        cy = shape_spec["cy"] * 20.0
        r = shape_spec["r"] * 20.0
        n = 64
        for i in range(n):
            ang = 2.0 * math.pi * i / n  # clockwise in Y-down screen coordinates
            pts.append((round(cx + r * math.cos(ang)), round(cy + r * math.sin(ang))))
    elif shape_spec["kind"] == "rrect":
        x0 = shape_spec["x0"] * 20.0
        y0 = shape_spec["y0"] * 20.0
        x1 = shape_spec["x1"] * 20.0
        y1 = shape_spec["y1"] * 20.0
        r = min(shape_spec["r"] * 20.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0)
        segs = 12
        # Top-right -> Bottom-right -> Bottom-left -> Top-left (clockwise in Y-down coords)
        corners = (
            (x1 - r, y0 + r, -math.pi / 2.0, 0.0),
            (x1 - r, y1 - r, 0.0, math.pi / 2.0),
            (x0 + r, y1 - r, math.pi / 2.0, math.pi),
            (x0 + r, y0 + r, math.pi, 1.5 * math.pi),
        )
        for ccx, ccy, a0, a1 in corners:
            for i in range(segs + 1):
                ang = a0 + (a1 - a0) * i / segs
                pts.append((round(ccx + r * math.cos(ang)), round(ccy + r * math.sin(ang))))
    else:
        raise ValueError(f"unknown shape kind: {shape_spec}")

    # Deduplicate consecutive identical vertices (and wrap-around duplicate)
    dedup = []
    for p in pts:
        if not dedup or dedup[-1] != p:
            dedup.append(p)
    if len(dedup) > 1 and dedup[0] == dedup[-1]:
        dedup.pop()
    assert len(dedup) >= 3, f"degenerate polygon: {dedup}"
    return dedup


def shape_tag(cid, bmp_id, w, h, shape_spec=None):
    tw, th = w * 20 // ART_SCALE, h * 20 // ART_SCALE
    x0, y0 = 32 * 20 - tw // 2, 32 * 20 - th // 2
    if shape_spec is not None:
        pts = silhouette_polygon(shape_spec)
    else:
        pts = [(x0, y0), (x0 + tw, y0), (x0 + tw, y0 + th), (x0, y0 + th)]
    min_x = min(p[0] for p in pts)
    max_x = max(p[0] for p in pts)
    min_y = min(p[1] for p in pts)
    max_y = max(p[1] for p in pts)

    b = Bits()
    rect(b, min_x, max_x, min_y, max_y)
    body = cid.to_bytes(2, "little") + b.align()
    m = Bits()
    m.ub(1, 1)
    sbits = 24
    m.ub(5, sbits); m.sb(sbits, (20 << 16) // ART_SCALE); m.sb(sbits, (20 << 16) // ART_SCALE)
    m.ub(1, 0)
    tbits = nbits_signed(x0, y0)
    m.ub(5, tbits); m.sb(tbits, x0); m.sb(tbits, y0)
    body += bytes([1, 0x41]) + bmp_id.to_bytes(2, "little") + m.align()
    body += bytes([0])
    s = Bits()
    s.ub(4, 1); s.ub(4, 0)
    sx, sy = pts[0]
    mb = nbits_signed(sx, sy)
    s.ub(1, 0); s.ub(5, 0b00011)
    s.ub(5, mb); s.sb(mb, sx); s.sb(mb, sy)
    s.ub(1, 1)
    for i in range(len(pts)):
        x_a, y_a = pts[i]
        x_b, y_b = pts[(i + 1) % len(pts)]
        dx, dy = x_b - x_a, y_b - y_a
        if dx == 0 and dy == 0:
            continue
        bits = max(nbits_signed(dx, dy), 2)
        n = bits - 2
        assert 0 <= n <= 15, f"edge delta out of range: ({dx}, {dy})"
        s.ub(1, 1); s.ub(1, 1); s.ub(4, n)
        if dx != 0 and dy != 0:
            s.ub(1, 1)  # GeneralLineFlag = 1
            s.sb(bits, dx)
            s.sb(bits, dy)
        elif dx != 0:
            s.ub(1, 0); s.ub(1, 0); s.sb(bits, dx)
        else:
            s.ub(1, 0); s.ub(1, 1); s.sb(bits, dy)
    s.ub(6, 0)
    return tag(2, body + s.align())


def sprite_tag(cid, shape_id):
    inner = tag(26, bytes([0x02]) + (1).to_bytes(2, "little") + shape_id.to_bytes(2, "little"))
    inner += tag(1, b"") + tag(0, b"")
    return tag(39, cid.to_bytes(2, "little") + (1).to_bytes(2, "little") + inner)


def main(src, art_dir, dst, root):
    d = open(src, "rb").read()
    if d[:3] != b"FWS":
        sys.exit("expected an uncompressed SWF (FWS)")
    nbits = d[8] >> 3
    o = 8 + (5 + 4 * nbits + 7) // 8 + 4
    shapes_path = os.path.join(art_dir, "shapes.json")
    shapes = json.load(open(shapes_path, "r", encoding="utf-8")) if os.path.exists(shapes_path) else {}
    defs, symbols = bytearray(), []
    cid = 1
    for path in sorted(glob.glob(os.path.join(art_dir, "Main_Button_*.png"))):
        name = os.path.basename(path)[:-4]
        bmp, w, h = bitmap_tag(cid, path)
        defs += bmp + shape_tag(cid + 1, cid, w, h, shapes.get(name)) + sprite_tag(cid + 2, cid + 1)
        symbols.append((cid + 2, PKG + name))
        cid += 3
    out = [d[8:o]]
    while o < len(d):
        start = o
        h = int.from_bytes(d[o:o + 2], "little")
        code, length = h >> 6, h & 63
        o += 2
        if length == 63:
            length = int.from_bytes(d[o:o + 4], "little")
            o += 4
        body = d[o:o + length]
        o += length
        if code == 82:
            out.append(bytes(defs))
            imp = b"input_icons_dsx_next.gfx\0" + bytes([1, 0]) + len(GAME_EXPORTS).to_bytes(2, "little")
            exp = len(GAME_EXPORTS).to_bytes(2, "little")
            for i, n in enumerate(GAME_EXPORTS):
                entry = (REEXPORT_ID + i).to_bytes(2, "little") + n.encode() + b"\0"
                imp += entry
                exp += entry
            out.append(tag(71, imp) + tag(56, exp))
            out.append(d[start:o])
        elif code == 76:
            entries = [(0, root)] + symbols
            sc = len(entries).to_bytes(2, "little")
            for i, n in entries:
                sc += i.to_bytes(2, "little") + n.encode() + b"\0"
            out.append(tag(76, sc))
        else:
            out.append(d[start:o])
        if code == 0:
            break
    body = b"".join(out)
    open(dst, "wb").write(b"FWS" + d[3:4] + (8 + len(body)).to_bytes(4, "little") + body)
    print(f"{len(symbols)} icon symbols")


if __name__ == "__main__":
    main(*sys.argv[1:5])
