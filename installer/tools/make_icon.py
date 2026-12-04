#!/usr/bin/env python3
"""Generate Material Cut icon assets with no third-party dependencies.

Outputs (relative to the project root):
  assets/app.ico        multi-size Windows icon (16..256)
  assets/icon_64.rgba   raw RGBA buffer used for the egui window icon
  assets/icon_preview.png  256px preview for humans

The artwork is the HighBlossom brand mark from the splash screen: two rounded
outline diamonds (silver left, crimson right, overlapping) on an ink tile.
"""

import math
import os
import struct
import zlib

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
ASSETS = os.path.join(ROOT, "assets")

MASTER = 256  # master render size

# --- palette -----------------------------------------------------------------
INK_TOP = (0x26, 0x27, 0x30)
INK_BOTTOM = (0x10, 0x11, 0x16)
SILVER = (0xAB, 0xAD, 0xB5)
SILVER_LIGHT = (0xD8, 0xDA, 0xE1)
CRIMSON = (0xC2, 0x22, 0x3A)
CRIMSON_BRIGHT = (0xE0, 0x32, 0x4B)


class Canvas:
    """Straight-alpha RGBA float canvas with analytic anti-aliasing."""

    def __init__(self, size):
        self.size = size
        self.buf = [[0.0, 0.0, 0.0, 0.0] for _ in range(size * size)]

    def _blend(self, idx, rgb, a):
        if a <= 0.0:
            return
        d = self.buf[idx]
        da = d[3]
        out_a = a + da * (1.0 - a)
        if out_a <= 0.0:
            return
        for c in range(3):
            d[c] = (rgb[c] * a + d[c] * da * (1.0 - a)) / out_a
        d[3] = out_a

    def rounded_rect(self, x0, y0, x1, y1, radius, rgb, alpha=1.0):
        cx, cy = (x0 + x1) / 2.0, (y0 + y1) / 2.0
        hw, hh = (x1 - x0) / 2.0, (y1 - y0) / 2.0
        r = min(radius, hw, hh)
        lo_x, hi_x = max(0, int(x0) - 2), min(self.size, int(x1) + 3)
        lo_y, hi_y = max(0, int(y0) - 2), min(self.size, int(y1) + 3)
        for y in range(lo_y, hi_y):
            py = y + 0.5
            for x in range(lo_x, hi_x):
                px = x + 0.5
                qx = abs(px - cx) - hw + r
                qy = abs(py - cy) - hh + r
                d = math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r
                cov = 0.5 - d
                if cov <= 0.0:
                    continue
                self._blend(y * self.size + x, rgb, min(1.0, cov) * alpha)

    def vertical_gradient(self, x0, y0, x1, y1, radius, top, bottom):
        cx, cy = (x0 + x1) / 2.0, (y0 + y1) / 2.0
        hw, hh = (x1 - x0) / 2.0, (y1 - y0) / 2.0
        r = min(radius, hw, hh)
        for y in range(int(y0) - 2, int(y1) + 3):
            if not (0 <= y < self.size):
                continue
            py = y + 0.5
            t = (py - y0) / max(1e-6, (y1 - y0))
            rgb = tuple(top[c] + (bottom[c] - top[c]) * t for c in range(3))
            for x in range(int(x0) - 2, int(x1) + 3):
                if not (0 <= x < self.size):
                    continue
                px = x + 0.5
                qx = abs(px - cx) - hw + r
                qy = abs(py - cy) - hh + r
                d = math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r
                cov = 0.5 - d
                if cov <= 0.0:
                    continue
                self._blend(y * self.size + x, rgb, min(1.0, cov))

    def stroke_polyline(self, pts, width, rgb, alpha=1.0):
        """Stroke a closed polyline with ~1px analytic anti-aliasing."""
        n = len(pts)
        half_w = width / 2.0
        lo_x = max(0, int(min(p[0] for p in pts)) - int(width) - 2)
        hi_x = min(self.size, int(max(p[0] for p in pts)) + int(width) + 3)
        lo_y = max(0, int(min(p[1] for p in pts)) - int(width) - 2)
        hi_y = min(self.size, int(max(p[1] for p in pts)) + int(width) + 3)
        for i in range(n):
            x1, y1 = pts[i]
            x2, y2 = pts[(i + 1) % n]
            sx, sy = x2 - x1, y2 - y1
            seg_len_sq = sx * sx + sy * sy
            bx0 = max(lo_x, int(min(x1, x2) - width - 2))
            bx1 = min(hi_x, int(max(x1, x2) + width + 3))
            by0 = max(lo_y, int(min(y1, y2) - width - 2))
            by1 = min(hi_y, int(max(y1, y2) + width + 3))
            for y in range(by0, by1):
                py = y + 0.5
                for x in range(bx0, bx1):
                    px = x + 0.5
                    if seg_len_sq > 0.0:
                        t = ((px - x1) * sx + (py - y1) * sy) / seg_len_sq
                        t = 0.0 if t < 0.0 else (1.0 if t > 1.0 else t)
                    else:
                        t = 0.0
                    dx = px - (x1 + t * sx)
                    dy = py - (y1 + t * sy)
                    d = math.sqrt(dx * dx + dy * dy)
                    cov = half_w + 0.5 - d
                    if cov <= 0.0:
                        continue
                    self._blend(y * self.size + x, rgb, min(1.0, cov) * alpha)

    def to_rgba(self):
        out = bytearray(self.size * self.size * 4)
        for i, (r, g, b, a) in enumerate(self.buf):
            out[i * 4 + 0] = max(0, min(255, int(round(r))))
            out[i * 4 + 1] = max(0, min(255, int(round(g))))
            out[i * 4 + 2] = max(0, min(255, int(round(b))))
            out[i * 4 + 3] = max(0, min(255, int(round(a * 255))))
        return bytes(out)


def diamond_path(center, half, corner):
    """Closed polyline of a rounded diamond: four 90-degree corner arcs joined
    by straight 45-degree edges. Mirrors `diamond_path` in src/splash.rs —
    screen coords, y grows downward."""
    dirs = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]
    inset = corner * math.sqrt(2.0)
    pts = []
    for ux, uy in dirs:
        vertex = (center[0] + ux * half, center[1] + uy * half)
        cx, cy = vertex[0] - ux * inset, vertex[1] - uy * inset
        base = math.atan2(uy, ux)
        for s in range(9):
            a = base - math.pi / 4.0 + (s / 8.0) * (math.pi / 2.0)
            pts.append((cx + math.cos(a) * corner, cy + math.sin(a) * corner))
    return pts


def render_master():
    c = Canvas(MASTER)
    # Ink tile
    c.vertical_gradient(8, 8, MASTER - 8, MASTER - 8, 56, INK_TOP, INK_BOTTOM)

    # Brand mark geometry (proportions of the splash logo, fitted to 256px):
    # two overlapping rounded outline diamonds — silver left, crimson right.
    cx = MASTER / 2.0
    cy = MASTER / 2.0 + 2.0
    half = 63.0
    corner = 10.5
    off = 16.5
    stroke_w = 7.0

    silver = diamond_path((cx - off, cy), half, corner)
    crimson = diamond_path((cx + off, cy), half, corner)

    # Faint wider underlay = the glow the splash draws behind each stroke.
    c.stroke_polyline(silver, stroke_w + 6.0, SILVER, alpha=0.18)
    c.stroke_polyline(crimson, stroke_w + 6.0, CRIMSON, alpha=0.22)
    # Silver diamond (behind, left), then crimson (in front, right).
    c.stroke_polyline(silver, stroke_w, SILVER)
    c.stroke_polyline(crimson, stroke_w, CRIMSON)
    return c


def downsample(rgba, src_size, dst_size):
    if dst_size == src_size:
        return rgba
    out = bytearray(dst_size * dst_size * 4)
    factor = src_size // dst_size
    for y in range(dst_size):
        for x in range(dst_size):
            r = g = b = a = 0
            for sy in range(factor):
                for sx in range(factor):
                    i = ((y * factor + sy) * src_size + (x * factor + sx)) * 4
                    r += rgba[i]
                    g += rgba[i + 1]
                    b += rgba[i + 2]
                    a += rgba[i + 3]
            n = factor * factor
            o = (y * dst_size + x) * 4
            out[o + 0] = r // n
            out[o + 1] = g // n
            out[o + 2] = b // n
            out[o + 3] = a // n
    return bytes(out)


def png_encode(size, rgba):
    raw = bytearray()
    stride = size * 4
    for y in range(size):
        raw.append(0)
        raw += rgba[y * stride:(y + 1) * stride]

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def ico_encode(images):
    count = len(images)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    entries = b""
    payload = b""
    for size, png in images:
        dim = 0 if size >= 256 else size
        entries += struct.pack(
            "<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset + len(payload)
        )
        payload += png
    return header + entries + payload


def main():
    os.makedirs(ASSETS, exist_ok=True)
    master = render_master().to_rgba()

    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = []
    for s in sizes:
        images.append((s, png_encode(s, downsample(master, MASTER, s))))

    ico_path = os.path.join(ASSETS, "app.ico")
    with open(ico_path, "wb") as f:
        f.write(ico_encode(images))

    with open(os.path.join(ASSETS, "icon_64.rgba"), "wb") as f:
        f.write(downsample(master, MASTER, 64))

    with open(os.path.join(ASSETS, "icon_preview.png"), "wb") as f:
        f.write(png_encode(MASTER, master))

    print(f"wrote {ico_path} ({os.path.getsize(ico_path)} bytes)")
    print("wrote assets/icon_64.rgba (64x64 RGBA)")
    print("wrote assets/icon_preview.png")


if __name__ == "__main__":
    main()
