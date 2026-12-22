#!/usr/bin/env python3
"""Procedural Rondone icon: a white swift wing on a blue rounded square.

No image libraries are needed. Shapes are described with signed distance
fields (analytic anti-aliasing) and written either as raw RGBA (for
`include_bytes!` in the binary) or as PNG (for the macOS .app iconset).

Usage:
    make-icon.py rgba <size> <out.rgba>
    make-icon.py png  <size> <out.png>
"""

import struct
import sys
import zlib

DESIGN = 64.0
CORNER_RADIUS = 14.0

BG_TOP = (59, 130, 246)      # #3b82f6
BG_BOTTOM = (29, 78, 216)    # #1d4ed8
FG = (255, 255, 255)


def clamp(value, low=0.0, high=1.0):
    return low if value < low else high if value > high else value


def bezier(p0, p1, p2, t):
    u = 1.0 - t
    return (
        u * u * p0[0] + 2 * u * t * p1[0] + t * t * p2[0],
        u * u * p0[1] + 2 * u * t * p1[1] + t * t * p2[1],
    )


def make_swoosh(p0, p1, p2, samples=36):
    return [bezier(p0, p1, p2, i / samples) for i in range(samples + 1)]


def taper(t, start_r, mid_r, end_r):
    if t <= 0.5:
        return start_r + (mid_r - start_r) * (t / 0.5)
    return mid_r + (end_r - mid_r) * ((t - 0.5) / 0.5)


def segment_distance(px, py, ax, ay, bx, by):
    vx, vy = bx - ax, by - ay
    wx, wy = px - ax, py - ay
    length_sq = vx * vx + vy * vy
    t = 0.0 if length_sq == 0 else clamp((wx * vx + wy * vy) / length_sq)
    cx, cy = ax + t * vx, ay + t * vy
    return ((px - cx) ** 2 + (py - cy) ** 2) ** 0.5


# Two tapered wings, defined in the 64x64 design space:
# (points, start radius, mid radius, end radius).
WINGS = [
    (make_swoosh((10.0, 47.0), (24.0, 9.0), (55.0, 17.0)), 1.2, 4.6, 1.4),
    (make_swoosh((15.0, 53.0), (30.0, 33.0), (49.0, 36.0)), 0.8, 2.4, 0.9),
]


def rounded_rect_sdf(x, y, size, radius):
    """Signed distance to a rounded square (negative inside)."""
    half = size / 2.0
    qx = abs(x - half) - (half - radius)
    qy = abs(y - half) - (half - radius)
    outside = ((max(qx, 0.0)) ** 2 + (max(qy, 0.0)) ** 2) ** 0.5
    inside = min(max(qx, qy), 0.0)
    return outside + inside - radius


def wing_mask(size):
    """Per-pixel wing coverage (0..1) for a `size` x `size` image."""
    scale = DESIGN / size
    mask = [0.0] * (size * size)
    for points, start_r, mid_r, end_r in WINGS:
        n = len(points) - 1
        for i in range(n):
            ax, ay = points[i]
            bx, by = points[i + 1]
            radius = taper((i + 0.5) / n, start_r, mid_r, end_r)
            x0 = max(0, int((min(ax, bx) - radius - 2.0) / scale))
            x1 = min(size - 1, int((max(ax, bx) + radius + 2.0) / scale) + 1)
            y0 = max(0, int((min(ay, by) - radius - 2.0) / scale))
            y1 = min(size - 1, int((max(ay, by) + radius + 2.0) / scale) + 1)
            for py in range(y0, y1 + 1):
                cy = (py + 0.5) * scale
                row = py * size
                for px in range(x0, x1 + 1):
                    cx = (px + 0.5) * scale
                    distance = segment_distance(cx, cy, ax, ay, bx, by) - radius
                    coverage = clamp(0.5 - distance / scale)
                    if coverage > 0.0 and coverage > mask[row + px]:
                        mask[row + px] = coverage
    return mask


def render(size):
    """Render the icon at `size` x `size`; returns straight-alpha RGBA bytes."""
    scale = DESIGN / size
    mask = wing_mask(size)
    out = bytearray()
    for py in range(size):
        cy = (py + 0.5) * scale
        t = cy / DESIGN
        bg_r = BG_TOP[0] + (BG_BOTTOM[0] - BG_TOP[0]) * t
        bg_g = BG_TOP[1] + (BG_BOTTOM[1] - BG_TOP[1]) * t
        bg_b = BG_TOP[2] + (BG_BOTTOM[2] - BG_TOP[2]) * t
        row = py * size
        for px in range(size):
            cx = (px + 0.5) * scale
            d = rounded_rect_sdf(cx, cy, DESIGN, CORNER_RADIUS)
            alpha = clamp(0.5 - d / scale)
            if alpha <= 0.0:
                out += b"\x00\x00\x00\x00"
                continue
            w = mask[row + px]
            r = bg_r + (FG[0] - bg_r) * w
            g = bg_g + (FG[1] - bg_g) * w
            b = bg_b + (FG[2] - bg_b) * w
            out += bytes((int(r + 0.5), int(g + 0.5), int(b + 0.5), int(alpha * 255 + 0.5)))
    return bytes(out)


def png_bytes(size, rgba):
    def chunk(kind, payload):
        body = kind + payload
        return (
            struct.pack(">I", len(payload))
            + body
            + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)
        )

    raw = bytearray()
    row = size * 4
    for y in range(size):
        raw.append(0)  # filter type: none
        raw += rgba[y * row : (y + 1) * row]
    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    return png


def write_png(path, size, rgba):
    with open(path, "wb") as handle:
        handle.write(png_bytes(size, rgba))


def write_ico(path, sizes):
    """ICO with PNG-compressed frames (supported since Windows Vista)."""
    frames = [(size, png_bytes(size, render(size))) for size in sizes]
    header = struct.pack("<HHH", 0, 1, len(frames))
    offset = len(header) + 16 * len(frames)
    directory = b""
    data = b""
    for size, png in frames:
        dim = 0 if size >= 256 else size
        directory += struct.pack(
            "<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset
        )
        data += png
        offset += len(png)
    with open(path, "wb") as handle:
        handle.write(header + directory + data)


def main():
    if len(sys.argv) != 4 or sys.argv[1] not in ("rgba", "png", "ico"):
        print(__doc__)
        return 2
    kind, arg, path = sys.argv[1], sys.argv[2], sys.argv[3]
    if kind == "ico":
        write_ico(path, [int(part) for part in arg.split(",")])
        return 0
    size = int(arg)
    rgba = render(size)
    if kind == "rgba":
        with open(path, "wb") as handle:
            handle.write(rgba)
    else:
        write_png(path, size, rgba)
    return 0


if __name__ == "__main__":
    sys.exit(main())
